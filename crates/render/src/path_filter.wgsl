// The reduced grid samples full pixels at hp * gi_pitch, with reverse-Z.
// There is no velocity for every mesh, so reject off-surface history and
// shorten its life on moving geometry and combat lights. Previous and
// current storage never alias.
struct PtReprojection {
    previous_clip: mat4x4<f32>,
    previous_world: mat4x4<f32>,
    extent: vec4<u32>,
    flags: vec4<u32>,
};
@group(0) @binding(2) var temporal_depth: texture_depth_2d;
@group(0) @binding(6) var temporal_normals: texture_2d<f32>;
// Temporal: raw sample. Spatial: stock GI for partial or missing data.
@group(0) @binding(8) var base_sky: texture_2d<f32>;
@group(0) @binding(9) var base_bounce: texture_2d<f32>;
@group(0) @binding(10) var history_sky: texture_2d<f32>;
@group(0) @binding(11) var history_bounce: texture_2d<f32>;
@group(0) @binding(12) var history_guide: texture_2d<f32>;
@group(0) @binding(13) var history_reflection: texture_2d<f32>;
@group(0) @binding(14) var raw_reflection: texture_2d<f32>;
@group(0) @binding(15) var filtered_sky: texture_storage_2d<rgba16float, write>;
@group(0) @binding(16) var filtered_bounce: texture_storage_2d<rgba16float, write>;
@group(0) @binding(17) var updated_guide: texture_storage_2d<rgba32float, write>;
@group(0) @binding(18) var forward_light: texture_storage_2d_array<rgba16float, write>;
@group(0) @binding(19) var updated_reflection: texture_storage_2d<rgba16float, write>;
@group(0) @binding(49) var<uniform> reprojection: PtReprojection;

fn pt_fold(v: vec2<f32>) -> vec2<f32> {
    return (vec2(1.) - abs(v.yx)) * select(vec2(-1.), vec2(1.), v >= vec2(0.));
}
fn pt_pack_normal(n: vec3<f32>) -> vec2<f32> {
    let v = n.xy / max(dot(vec3(1.), abs(n)), 1e-6);
    return select(v, pt_fold(v), n.z < 0.);
}
fn pt_open_normal(v: vec2<f32>) -> vec3<f32> {
    let z = 1. - abs(v.x) - abs(v.y);
    return safe_direction(vec3(select(v, pt_fold(v), z < 0.), z));
}

fn pt_ndc(hp: vec2<i32>, pitch: i32) -> vec2<f32> {
    let dim = vec2<i32>(reprojection.extent.xy);
    let fp = min(hp * pitch, dim - vec2(1));
    return (vec2<f32>(fp) + vec2(.5)) / vec2<f32>(dim) * vec2(2., -2.) + vec2(-1., 1.);
}
fn pt_unproject(clip: vec2<f32>, depth_value: f32, inv: mat4x4<f32>) -> vec3<f32> {
    let world = inv * vec4(clip, depth_value, 1.);
    if !(abs(world.w) > 1e-8) {return vec3(1e9);}
    return world.xyz / world.w;
}
fn pt_footprint(ndc:vec2<f32>, d:f32, pos:vec3<f32>, pitch:i32) -> f32 {
    let dy = 2. * f32(pitch) / f32(reprojection.extent.y);
    let next = pt_unproject(ndc + vec2(0., dy), d, p.world_from_clip);
    return clamp(distance(next, pos), 0.02, 128.);
}

struct PtHistory {
    sky: vec4<f32>,
    bounce: vec4<f32>,
    reflection: vec4<f32>,
    age: u32,
    reflection_age: u32,
};
fn pt_reproject(pos: vec3<f32>, normal:vec3<f32>, material: u32, band: u32, pitch:i32,
                dim:vec2<i32>, width:f32) -> PtHistory {
    let missing = vec4(0., 0., 0., -1.);
    let empty = PtHistory(missing, vec4(0.), missing, 0u, 0u);
    if reprojection.extent.z == 0u {return empty;}
    let projected = reprojection.previous_clip * vec4(pos, 1.);
    if !(projected.w > 1e-8 && projected.z > 0. && projected.z <= projected.w) {return empty;}
    let uv = projected.xy / projected.w * vec2(.5, -.5) + vec2(.5);
    if !all(uv >= vec2(0.)) || !all(uv < vec2(1.)) {return empty;}
    let prev_fp = uv * vec2<f32>(reprojection.extent.xy) - vec2(.5);
    let q = vec2<i32>(floor(prev_fp / f32(pitch) + vec2(.5)));
    if any(q < vec2(0)) || any(q >= dim) {return empty;}
    let guide = textureLoad(history_guide, q, 0);
    if !(guide.x > 0.) || (u32(guide.w) & 15u) != material {return empty;}
    let age = ((u32(guide.w) >> 6u) & 63u) + 1u;
    if age > reprojection.extent.w {return empty;}
    let old_n = pt_open_normal(guide.yz);
    if dot(normal, old_n) < .953 {return empty;}
    let delta = pt_unproject(pt_ndc(q,pitch), guide.x, reprojection.previous_world) - pos;
    let plane_error = max(abs(dot(delta, normal)), abs(dot(delta, old_n)));
    if !(plane_error <= .12 + .38 * width && dot(delta, delta) < .09 + 4. * width * width) {
        return empty;
    }
    let indirect = textureLoad(history_bounce, q, 0);
    if !(indirect.w > 0.) {return empty;}
    // The diffuse term survives a pan. Reflection also depends on the
    // direction to the eye, and on smaller changes of the normal.
    // Diffuse samples are interleaved more frequently. A diffuse update
    // must not renew an old highlight on a moving or demolished surface.
    var reflection = missing;
    let reflection_age = (u32(guide.w) >> 12u) + 1u;
    let reflection_limit = reprojection.flags.y >> 2u;
    if reflection_age <= reflection_limit && band < 3u && ((u32(guide.w) >> 4u) & 3u) == band
       && dot(old_n,normal) > .986 {
        let c = p.world_from_clip[2];
        let h = reprojection.previous_world[2];
        let eye = safe_direction(c.xyz - pos*c.w);
        let last = safe_direction(h.xyz - (pos+delta)*h.w);
        if dot(eye,last) > .996 {
            reflection = textureLoad(history_reflection,q,0);
        }
    }
    return PtHistory(textureLoad(history_sky, q, 0), indirect, reflection, age,
                     select(0u, reflection_age, reflection.w >= 0.));
}

@compute @workgroup_size(8, 8, 1)
fn accumulate(@builtin(global_invocation_id) id: vec3<u32>) {
    let hp = vec2<i32>(id.xy);
    let dim = vec2<i32>(textureDimensions(filtered_sky));
    if any(hp >= dim) {return;}
    let full = vec2<i32>(reprojection.extent.xy);
    let pitch = gi_pitch(full, dim);
    let fp = min(hp * pitch, full - vec2(1));
    let depth_value = textureLoad(temporal_depth, fp, 0);
    let encoded = textureLoad(surface_id, fp, 0).x;
    let surface = encoded & 15u;
    let material = select(surface, 0u, surface == 15u);
    let normal_sample = textureLoad(temporal_normals, fp, 0);
    let n = safe_direction(normal_sample.xyz * 2. - vec3(1.));
    let band = gi_reflection_band(material,normal_sample.w);
    let ndc = pt_ndc(hp,pitch);
    let pos = pt_unproject(ndc,depth_value,p.world_from_clip);
    if !(depth_value > 0.) || (encoded & 32u) != 0u || !all(abs(pos) < vec3(1e6)) || !(dot(n,n) > .99) {
        textureStore(filtered_sky, hp, vec4(0.,0.,0.,-1.));
        textureStore(filtered_bounce, hp, vec4(0.));
        textureStore(updated_guide, hp, vec4(0.));
        textureStore(updated_reflection, hp, vec4(0.,0.,0.,-1.));
        return;
    }
    let width = pt_footprint(ndc,depth_value,pos,pitch);
    let old = pt_reproject(pos,n,material,band,pitch,dim,width);
    let sample_gi = textureLoad(base_bounce,hp,0);
    var sky = old.sky;
    var bounce = old.bounce.xyz;
    let cap = f32(max(reprojection.flags.w, reprojection.extent.z));
    var count = min(old.bounce.w,cap);
    var age = old.age;
    var reflection_age = old.reflection_age;
    var reflected = old.reflection;
    if sample_gi.w > 0. {
        let sample_vis = textureLoad(base_sky,hp,0);
        // Failed traversals provide no evidence. Count the accepted
        // samples even on the first frame after a history reset.
        let add = min(sample_gi.w, f32(reprojection.flags.w));
        count = min(count + add, cap);
        let blend = add/count;
        var sun = sky.w;
        if sample_vis.w >= 0. {
            sun = select(sample_vis.w, mix(sun, sample_vis.w, max(blend,.18)), sun >= 0.);
        }
        sky = vec4(mix(sky.xyz,sample_vis.xyz,blend),sun);
        bounce = mix(bounce,sample_gi.xyz,blend);
        let gloss = textureLoad(raw_reflection,hp,0);
        if gloss.w >= 0. {
            let f = select(1.,max(blend,.22),reflected.w>=0.);
            reflected = mix(reflected,gloss,f);
            reflection_age = 0u;
        }
        age = 0u;
    }
    textureStore(updated_reflection,hp,reflected);
    textureStore(filtered_sky,hp,sky);
    textureStore(filtered_bounce,hp,vec4(bounce,count));
    // RGBA32F. 4 material bits, 2 lobe bits, 6 diffuse and 7 gloss age bits.
    let tag = material | (band << 4u) | (age << 6u) | (reflection_age << 12u);
    textureStore(updated_guide,hp,vec4(depth_value,pt_pack_normal(n),f32(tag)));
}

// A guide is written even at receivers without a new sample. The spatial
// pass borrows nearby light on the same plane but never writes these borrowed
// estimates into history. This prevents accumulating spatial blur each frame.
@compute @workgroup_size(8, 8, 1)
fn resolve(@builtin(global_invocation_id) id: vec3<u32>) {
    let hp = vec2<i32>(id.xy);
    let dim = vec2<i32>(textureDimensions(filtered_sky));
    if any(hp >= dim) {return;}
    let original_sky = textureLoad(base_sky,hp,0);
    let original_gi = textureLoad(base_bounce,hp,0);
    let own = textureLoad(history_guide,hp,0);
    var result_sky = original_sky;
    var result_gi = original_gi;
    let forward = (reprojection.flags.y & 2u) != 0u;
    let pitch = gi_pitch(vec2<i32>(reprojection.extent.xy),dim);
    var face_sky = vec4(1.,1.,1.,-1.);
    var face_bounce = vec4(0.);
    var face_reflection = vec4(0.);
    var ground_reflection = vec4(0.);
    if original_sky.w >= .5 && own.x > 0. {
        let ndc = pt_ndc(hp,pitch);
        let pos = pt_unproject(ndc,own.x,p.world_from_clip);
        let n = pt_open_normal(own.yz);
        let m = u32(own.w) & 15u;
        let width = pt_footprint(ndc,own.x,pos,pitch);
        let radius = min(i32(reprojection.flags.z),2);
        var sky_sum = vec3(0.);
        var reflected = vec4(0.);
        var reflect_w = 0.;
        var sun_sum = vec2(0.);
        var sum = vec4(0.);
        var total = 0.;
        var support = 0.;
        for (var y=-radius;y<=radius;y++) {
            for (var x=-radius;x<=radius;x++) {
                let q = hp + vec2(x,y);
                if any(q < vec2(0)) || any(q >= dim) {continue;}
                let light = textureLoad(history_bounce,q,0);
                if !(light.w > 0.) {continue;}
                let guide = textureLoad(history_guide,q,0);
                if !(guide.x > 0.) || (u32(guide.w) & 15u) != m {continue;}
                let on = pt_open_normal(guide.yz);
                let alignment = dot(on,n);
                if alignment < .89 {continue;}
                let delta = pt_unproject(pt_ndc(q,pitch),guide.x,p.world_from_clip) - pos;
                let plane = max(abs(dot(delta,n)),abs(dot(delta,on))) / (.18+.63*width);
                let dsq = dot(delta,delta) / (.25+width*width);
                if !(plane < 1. && dsq < 28.) {continue;}
                let spatial = 1. / (1. + .24*dsq);
                let guide_weight = (1.-plane*plane) * smoothstep(.89,.99,alignment);
                let age = f32((u32(guide.w) >> 6u) & 63u) / max(1., f32(reprojection.extent.w));
                let quality = spatial * guide_weight * (1.-.55*age);
                let w = quality * min(4.,sqrt(light.w));
                let visible = textureLoad(history_sky,q,0);
                if (forward || m != 0u) && alignment > .97 && ((u32(own.w) >> 4u) & 3u) < 3u
                   && ((u32(own.w) ^ u32(guide.w)) & 48u) == 0u {
                    let gloss = textureLoad(history_reflection,q,0);
                    if gloss.w >= 0. {
                        let amount = w * spatial * smoothstep(.97,.999,alignment);
                        reflected += amount * gloss;
                        reflect_w += amount;
                    }
                }
                sky_sum += visible.xyz * w;
                total += w;
                support += quality * light.w;
                // Keep the solar contact edge narrower than diffuse GI.
                if visible.w >= 0. {
                    sun_sum += vec2(visible.w,1.) * (w * spatial * spatial);
                }
                // An isolated glossy glint must not light the whole kernel.
                // Relax this robust weight as estimates converge.
                let lum = dot(light.xyz,vec3(.2126,.7152,.0722));
                let robust = w / (1. + lum/(1.5+light.w));
                sum += vec4(light.xyz,1.) * robust;
            }
        }
        if total > 1e-4 && sum.w > 1e-5 {
            var sky = clamp(sky_sum/total, vec3(0.), vec3(1.));
            var bounce = sum.xyz/sum.w;
            if m == 0u && (reprojection.flags.y & 1u) != 0u && !forward {
                // Bevy already integrated the L1 volume in this material.
                sky = mix(vec3(1.),sky,.55);
                bounce *= .55;
            }
            // Let the stable broad field carry sparse, moving or newly
            // exposed receivers until the neighbourhood has enough rays.
            let weight = min(.97,support/(support+7.));
            var sun = original_sky.w;
            if sun_sum.y > .001 {
                let observed = saturate(sun_sum.x/sun_sum.y);
                if sun >= .95 {
                    sun = 1. + mix(saturate(sun-1.),observed,weight*min(1.,sun_sum.y*.6));
                } else if sun_sum.y > 1.2 && weight > .45 {
                    sun = 1. + observed;
                }
            }
            if m != 0u {
                // Coverage stays premultiplied through both filters. A
                // single isolated sample cannot replace the entire sky.
                ground_reflection = reflected * (weight / max(1.5, reflect_w));
            }
            if forward && m == 0u {
                // Bevy will apply these values once, before exposure and
                // emissive. Only the residual stock term reaches composite.
                let solar = select(-1., saturate(sun_sum.x/max(sun_sum.y,.001)),sun_sum.y>.55);
                face_sky = vec4(sky,solar);
                face_bounce = vec4(bounce,weight);
                face_reflection = reflected / max(1.5,reflect_w);
                sky = vec3(1.);
                bounce = vec3(0.);
                sun = original_sky.w;
                if solar >= 0. && sun >= .95 {
                    sun = 1. + mix(saturate(sun-1.),1.,weight);
                }
            }
            result_sky = vec4(mix(original_sky.xyz,sky,weight),sun);
            // Binary16 can represent m, m+.25 and all intervening
            // confidence steps. Rounding still gives the material code.
            result_gi = vec4(mix(original_gi.xyz,bounce,weight),original_gi.w + .25*weight);
        }
    }
    if forward {
        // A zero confidence clears a reused pixel, including disocclusions.
        // Split reverse Z before half conversion to preserve small details
        // in orthographic views. Reserve the first guide as a validity tag.
        textureStore(forward_light,hp,1,face_bounce);
        if all(hp==vec2(0)) {
            textureStore(forward_light,hp,2,vec4(-1.,f32(pitch),0.,0.));
        } else if face_bounce.w > 0. {
            let scaled = own.x*1024.;
            textureStore(forward_light,hp,0,face_sky);
            textureStore(forward_light,hp,2,vec4(floor(scaled),fract(scaled),own.yz));
            // Coverage in [0,1] and the two-bit lobe index are disjoint
            // even after conversion to binary16. Layer 3 is read unfiltered.
            let band = f32((u32(own.w) >> 4u) & 3u);
            let lobe = vec4(face_reflection.rgb,saturate(face_reflection.w)+2.*band);
            textureStore(forward_light,hp,3,lobe);
        }
    }
    // Also overwrite misses. Never carry a lobe across a disocclusion.
    textureStore(updated_reflection,hp,ground_reflection);
    textureStore(filtered_sky,hp,result_sky);
    textureStore(filtered_bounce,hp,result_gi);
}

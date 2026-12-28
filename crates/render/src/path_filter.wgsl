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
@group(0) @binding(15) var filtered_sky: texture_storage_2d<rgba16float, write>;
@group(0) @binding(16) var filtered_bounce: texture_storage_2d<rgba16float, write>;
@group(0) @binding(17) var updated_guide: texture_storage_2d<rgba32float, write>;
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
    age: u32,
};
fn pt_reproject(pos: vec3<f32>, normal:vec3<f32>, material: u32, pitch:i32,
                dim:vec2<i32>, width:f32) -> PtHistory {
    let empty = PtHistory(vec4(0., 0., 0., -1.), vec4(0.), 0u);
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
    let age = (u32(guide.w) >> 4u) + 1u;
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
    return PtHistory(textureLoad(history_sky, q, 0), indirect, age);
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
    let n = safe_direction(textureLoad(temporal_normals, fp, 0).xyz * 2. - vec3(1.));
    let ndc = pt_ndc(hp,pitch);
    let pos = pt_unproject(ndc,depth_value,p.world_from_clip);
    if !(depth_value > 0.) || (encoded & 32u) != 0u || !all(abs(pos) < vec3(1e6)) || !(dot(n,n) > .99) {
        textureStore(filtered_sky, hp, vec4(0.,0.,0.,-1.));
        textureStore(filtered_bounce, hp, vec4(0.));
        textureStore(updated_guide, hp, vec4(0.));
        return;
    }
    let width = pt_footprint(ndc,depth_value,pos,pitch);
    let old = pt_reproject(pos,n,material,pitch,dim,width);
    let sample_gi = textureLoad(base_bounce,hp,0);
    var sky = old.sky;
    var bounce = old.bounce.xyz;
    let cap = max(1.,f32(reprojection.extent.z));
    var count = min(old.bounce.w,cap);
    var age = old.age;
    if sample_gi.w > 0. {
        let sample_vis = textureLoad(base_sky,hp,0);
        let add = min(cap,f32(reprojection.flags.w));
        count = min(count + add, cap);
        let blend = add/count;
        var sun = sky.w;
        if sample_vis.w >= 0. {
            sun = select(sample_vis.w, mix(sun, sample_vis.w, max(blend,.18)), sun >= 0.);
        }
        sky = vec4(mix(sky.xyz,sample_vis.xyz,blend),sun);
        bounce = mix(bounce,sample_gi.xyz,blend);
        age = 0u;
    }
    textureStore(filtered_sky,hp,sky);
    textureStore(filtered_bounce,hp,vec4(bounce,count));
    textureStore(updated_guide,hp,vec4(depth_value,pt_pack_normal(n),f32(material + age*16u)));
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
    if original_sky.w >= .5 && own.x > 0. {
        let pitch = gi_pitch(vec2<i32>(reprojection.extent.xy),dim);
        let ndc = pt_ndc(hp,pitch);
        let pos = pt_unproject(ndc,own.x,p.world_from_clip);
        let n = pt_open_normal(own.yz);
        let m = u32(own.w) & 15u;
        let width = pt_footprint(ndc,own.x,pos,pitch);
        let radius = min(i32(reprojection.flags.z),2);
        var sky_sum = vec3(0.);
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
                let age = f32(u32(guide.w) >> 4u) / max(1., f32(reprojection.extent.w));
                let quality = spatial * guide_weight * (1.-.55*age);
                let w = quality * min(4.,sqrt(light.w));
                let visible = textureLoad(history_sky,q,0);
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
            if m == 0u && reprojection.flags.y != 0u {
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
            result_sky = vec4(mix(original_sky.xyz,sky,weight),sun);
            // Binary16 can represent m, m+.25 and all intervening
            // confidence steps. Rounding still gives the material code.
            result_gi = vec4(mix(original_gi.xyz,bounce,weight),original_gi.w + .25*weight);
        }
    }
    textureStore(filtered_sky,hp,result_sky);
    textureStore(filtered_bounce,hp,result_gi);
}

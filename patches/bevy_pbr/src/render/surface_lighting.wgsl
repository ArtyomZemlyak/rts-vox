#define_import_path bevy_pbr::surface_lighting

// Rendered incident light before the material response. Keep it separate
// from emissive light, exposed display colour and the diffuse albedo.
struct SurfaceSample {
    sky: vec3<f32>,
    sun: f32,
    bounce: vec3<f32>,
    weight: f32,
    reflection: vec4<f32>,
}

fn surface_normal(encoded: vec2<f32>) -> vec3<f32> {
    let z = 1.0 - abs(encoded.x) - abs(encoded.y);
    let unfolded = (vec2(1.) - abs(encoded.yx)) * select(vec2(-1.),vec2(1.),encoded>=vec2(0.));
    let n = vec3(select(encoded,unfolded,z<0.),z);
    return n * inverseSqrt(max(1.e-8,dot(n,n)));
}

// Bevy works in scene units. The debris renderer works in exposed units,
// so it passes 1 for exposure. Neither reads the colour of the other.
fn local_incident(field: texture_2d_array<f32>, pixel: vec2<f32>, position: vec3<f32>,
                  normal: vec3<f32>, roughness: f32, viewport: vec4<f32>,
                  world_from_clip: mat4x4<f32>, clip_w: f32,
                  vertical_scale: f32, exposure: f32) -> SurfaceSample {
    let empty = SurfaceSample(vec3(1.), -1., vec3(0.), 0., vec4(0.));
    let dims = vec2<i32>(textureDimensions(field));
    if any(dims <= vec2(1)) || textureNumLayers(field)<4u {return empty;}
    // The marker is cleared by the producer before any pass in this frame.
    // It turns valid only with the spatial resolve, including after a resize.
    let marker = textureLoad(field,vec2(0),2,0);
    if marker.x != -1. {return empty;}
    let extent = viewport.zw;
    let pitch = i32(marker.y);
    if pitch < 2 || pitch > 3 || any((vec2<i32>(extent)+vec2(pitch-1))/pitch!=dims) {return empty;}
    let local_pixel = pixel-viewport.xy;
    if any(local_pixel < vec2(0.)) || any(local_pixel >= extent) {return empty;}
    let fp = vec2<i32>(local_pixel);
    let base = fp / pitch;
    let tail = vec2<f32>(fp - base*pitch)/f32(pitch);
    var sky = vec3(0.);
    var sun = vec2(0.);
    var bounce = vec3(0.);
    var reflected = vec4(0.);
    var support = 0.;
    let width = 2.*f32(pitch)*abs(clip_w) /
        max(abs(vertical_scale)*extent.y,1e-5);
    for (var y=0;y<2;y++) {
        for (var x=0;x<2;x++) {
            let slot = min(base+vec2(x,y),dims-vec2(1));
            let axis = select(vec2(1.)-tail,tail,vec2(x==1,y==1));
            let w = axis.x*axis.y;
            if w<=0. {continue;}
            let history = textureLoad(field,slot,1,0);
            if history.w<=0. {continue;}
            let guide = textureLoad(field,slot,2,0);
            if guide.x < 0. {continue;}
            let alignment = dot(normal,surface_normal(guide.zw));
            if alignment < .89 {continue;}
            let d = (guide.x+guide.y)/1024.;
            let ndc = (vec2<f32>(slot*pitch)+vec2(.5))/extent*vec2(2.,-2.)+vec2(-1.,1.);
            let world = world_from_clip*vec4(ndc,d,1.);
            if !(abs(world.w)>1e-8) {continue;}
            let delta = world.xyz/world.w-position;
            if !(abs(dot(normal,delta)) < .16+.43*width && dot(delta,delta) < .24+4.*width*width) {continue;}
            let sample_weight = w*history.w*smoothstep(.89,.99,alignment);
            let visible = textureLoad(field,slot,0,0);
            sky += visible.xyz*sample_weight;
            if visible.w>=0. {sun+=vec2(visible.w,1.)*sample_weight;}
            bounce += history.xyz*sample_weight;
            // The four irradiance taps can straddle two coplanar finishes.
            // Keep diffuse and sun support, discard only a mismatched lobe.
            let lobe = textureLoad(field,slot,3,0);
            let band = floor(.5*lobe.a);
            let slot_id = min(3u,u32(band));
            let bounds = vec4(0.,.20,.36,.62);
            let top = vec4(.20,.36,.62,1.);
            let error_r = abs(roughness-clamp(roughness,bounds[slot_id],top[slot_id]));
            let agree = 1.-smoothstep(.012,.115,error_r);
            reflected += vec4(lobe.rgb,saturate(lobe.a-2.*band))*(sample_weight*agree);
            support += sample_weight;
        }
    }
    if support<=.001 {return empty;}
    let visibility = select(-1.,sun.x/max(.001,sun.y),sun.y>.2*support);
    // Convert the returned radiance exactly once, leaving visibility alone.
    let scale = 1./(max(exposure,1e-8)*support);
    return SurfaceSample(sky/support,visibility,bounce*scale,min(1.,support),
        vec4(reflected.rgb*scale,reflected.a/support));
}

// Common exposed irradiance for the ground and the fragment meshlet pass.
// Both read the view's Bevy GpuLights and the same atmosphere textures.
struct WorldSky {
    world_to_atmosphere:mat4x4<f32>,
    probe_from_world:mat4x4<f32>,
    info:vec4<f32>,
}
@group(0) @binding(35) var solar_lut:texture_2d<f32>;
@group(0) @binding(36) var sky_diffuse:texture_cube<f32>;
@group(0) @binding(37) var sky_filter:sampler;

// Exposed direct irradiance divided by pi. Use the same sunlight and
// transmittance field as Bevy's opaque pass. The height mapping follows
// Bruneton's distance to the horizon, not a linear UV in altitude.
fn surface_sun(scene_sky:WorldSky,pos:vec3<f32>,sun:vec3<f32>)->vec3<f32> {
    let fallback=p.key_rgb.rgb*p.sun.w;
    let ground=scene_sky.info.x;
    let outer=scene_sky.info.y;
    if p.world_quality.z<0.5 || ground<=0.0 || outer<=ground || mesh_lights.n_directional_lights==0u {
        return fallback;
    }
    let light=&mesh_lights.directional_lights[0];
    if dot((*light).direction_to_light,sun)<.999 {return fallback;}
    let v=(scene_sky.world_to_atmosphere*vec4(pos,1.)).xyz;
    let height=clamp(length(v),ground,outer);
    let elevation=dot(v*inverseSqrt(max(dot(v,v),1e-10)),sun);
    let projection=height*elevation;
    let shell=sqrt((outer-ground)*(outer+ground));
    let horizon=sqrt((height-ground)*(height+ground));
    let straight=outer-height;
    let dist=sqrt(projection*projection+straight*(height+outer))-projection;
    let uv=vec2((dist-straight)/max(1.,shell+horizon-straight),horizon/shell);
    let transmission=textureSampleLevel(solar_lut,sky_filter,uv,0.).rgb;
    // The LUT can be allocated before its first compute submission.
    if all(transmission<=vec3(0.)) && elevation>0.0 {return fallback;}
    return (*light).color.rgb*transmission*(scene_sky.info.z/3.14159265);
}

fn surface_irradiance(scene_sky:WorldSky,n:vec3<f32>,fallback:vec3<f32>)->vec3<f32> {
    if scene_sky.info.w<=0.0 || p.world_quality.z<0.5 {return fallback;}
    let local=(scene_sky.probe_from_world*vec4(n,0.)).xyz;
    let irradiance=textureSampleLevel(sky_diffuse,sky_filter,local*vec3(1.,1.,-1.),0.).rgb;
    if all(irradiance<=vec3(0.)) {return fallback;}
    return irradiance*scene_sky.info.w+mesh_lights.ambient_color.rgb*scene_sky.info.z;
}

// Disney diffuse for parity with Bevy. L.H squared follows from
// the cosine between unit light and view. Solar already includes 1/pi.
fn diffuse_scatter(n:vec3<f32>,v:vec3<f32>,l:vec3<f32>,roughness:f32)->f32 {
    let edge=roughness*roughness*(1.0+dot(l,v))-.5;
    let a=vec2(1.)-saturate(vec2(dot(l,n),dot(v,n)));
    let aa=a*a;
    let f=vec2(1.)+edge*aa*aa*a;
    return f.x*f.y;
}

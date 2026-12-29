// Common exposed irradiance for the ground and the fragment meshlet pass.
// Both read the view's Bevy GpuLights and the same atmosphere textures.
struct WorldSky {
    world_to_atmosphere:mat4x4<f32>,
    probe_from_world:mat4x4<f32>,
    info:vec4<f32>,
    cloud_pivot:vec4<f32>,
}
@group(0) @binding(35) var solar_lut:texture_2d<f32>;
@group(0) @binding(36) var sky_diffuse:texture_cube<f32>;
@group(0) @binding(37) var sky_filter:sampler;
@group(0) @binding(40) var solar_transmission:texture_2d<f32>;
@group(0) @binding(50) var sky_specular:texture_cube<f32>;

// Only replace the composite approximation when Bevy attached the
// projector to the same sun. Other sites and unsupported adapters keep
// the earlier path.
fn projected_light()->bool {
    return p.world_quality.x>0.5 && mesh_lights.n_directional_lights>0u &&
        mesh_lights.directional_lights[0].decal_index!=0xffffffffu;
}

// Inverse of the tiled projector in gas/clouds.rs. Travel down the
// sunlight ray to the horizontal reference plane, then rotate into the
// Bevy light's right and projected up axes. Moving up the ray must never
// move a shadow on the ground. Clamp the sampler after periodic wrapping.
fn projected_sun(scene_sky:WorldSky,pos:vec3<f32>)->f32 {
    let sun=p.sun.xyz;
    let az=sun.xz*inverseSqrt(max(dot(sun.xz,sun.xz),1e-10));
    let pivot=scene_sky.cloud_pivot.xz+vec2(21.,12.)*p.world_quality.y;
    let q=pos.xz-pivot-sun.xz*((pos.y-scene_sky.cloud_pivot.y)/sun.y);
    let uv=0.5-vec2(dot(q,vec2(az.y,-az.x)),dot(q,az))/13600.;
    return textureSampleLevel(solar_transmission,sky_filter,fract(uv),0.).r;
}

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

// surface_sun already contains the Lambert 1/pi. A microfacet BRDF
// includes its own distribution normalization. Undo the diffuse factor
// once for the physical sky, preserving the historical editor look.
fn specular_sun(irradiance_over_pi:vec3<f32>,shared_sky:bool)->vec3<f32> {
    return irradiance_over_pi*select(1.,3.14159265,shared_sky);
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

// Bounded toroidal L1 radiance clipmap helper (`(Rx, 6*Ry, Rz)` Ambient Cube).
// Pure function taking texture & sampler explicitly so all consumers
// (terrain, water, plumes, debris, radiance cache) keep their exact slot budgets.
fn eval_l1_radiance_volume(
    l1_tex:texture_3d<f32>,
    l1_smp:sampler,
    world_pos:vec3<f32>,
    normal:vec3<f32>,
    origin_spacing:vec4<f32>,
    dims_inv:vec4<f32>,
)->vec4<f32> {
    let spacing=max(origin_spacing.w,1.0);
    let ry=max(dims_inv.y,1.0);
    let inv_h=1.0/(6.0*ry);
    let y_local=clamp((world_pos.y-origin_spacing.y)/spacing,0.502,ry-0.502);
    let u=world_pos.x*dims_inv.w;
    let w=world_pos.z*dims_inv.w;
    let fx=select(1.0,0.0,normal.x>=0.0);
    let fy=select(3.0,2.0,normal.y>=0.0);
    let fz=select(5.0,4.0,normal.z>=0.0);
    let sx=textureSampleLevel(l1_tex,l1_smp,vec3(u,(fx*ry+y_local)*inv_h,w),0.0);
    let sy=textureSampleLevel(l1_tex,l1_smp,vec3(u,(fy*ry+y_local)*inv_h,w),0.0);
    let sz=textureSampleLevel(l1_tex,l1_smp,vec3(u,(fz*ry+y_local)*inv_h,w),0.0);
    let nn=normal*normal;
    let bounce=max(sx.rgb*nn.x+sy.rgb*nn.y+sz.rgb*nn.z,vec3(0.0));
    let sky_vis=clamp(sx.a*nn.x+sy.a*nn.y+sz.a*nn.z,0.0,1.0);
    return vec4(bounce,sky_vis);
}

fn surface_irradiance_with_l1(
    scene_sky:WorldSky,
    l1_tex:texture_3d<f32>,
    l1_smp:sampler,
    world_pos:vec3<f32>,
    normal:vec3<f32>,
    fallback:vec3<f32>,
    origin_spacing:vec4<f32>,
    dims_inv:vec4<f32>,
    blend:f32,
)->vec3<f32> {
    let sky=surface_irradiance(scene_sky,normal,fallback);
    let w=clamp(blend,0.0,1.0);
    if w<=0.001 {return sky;}
    let l1=eval_l1_radiance_volume(l1_tex,l1_smp,world_pos,normal,origin_spacing,dims_inv);
    return sky*mix(1.0,mix(0.28,1.0,l1.a),w)+l1.rgb*w;
}

// Radiance and irradiance are different parts of the same view probe.
// Sample the former for a glossy lobe. The fallback stays available until
// the atmosphere has generated a valid cubemap, including after a resize.
fn has_glossy_probe(view_sky:WorldSky)->bool {
    return p.world_quality.z>.5 && view_sky.info.w>0.;
}

// A stochastic path already chose its outgoing direction. It needs the
// incoming radiance along that ray, with no second convolution of the BRDF.
fn probe_radiance(view_sky:WorldSky,sample_dir:vec3<f32>,lod:f32)->vec4<f32> {
    if !has_glossy_probe(view_sky) {return vec4(0.);}
    let local=(view_sky.probe_from_world*vec4(sample_dir,0.)).xyz;
    if dot(local,local)<1.e-10 {return vec4(0.);}
    let incoming=textureSampleLevel(sky_specular,sky_filter,local*vec3(1.,1.,-1.),lod).rgb;
    if all(incoming<=vec3(0.)) {return vec4(0.);}
    return vec4(max(incoming,vec3(0.))*view_sky.info.w,1.);
}

fn reflected_probe(view_sky:WorldSky,n:vec3<f32>,ray:vec3<f32>,perceptual:f32)->vec4<f32> {
    if !has_glossy_probe(view_sky) {return vec4(0.);}
    // Match Bevy's specular dominant direction, handedness and mip chain.
    // The camera exposure and light intensity are already in info.w.
    let width=clamp(perceptual,.089,1.);
    let alpha=width*width;
    let smoothness=1.-alpha;
    let sample_dir=mix(n,ray,smoothness*(sqrt(smoothness)+alpha));
    return probe_radiance(view_sky,sample_dir,width*f32(textureNumLevels(sky_specular)-1u));
}

// Same analytic split-sum approximation as bevy_pbr's F_AB without
// a DFG texture. F0=0 probes used as diffuse light meters stay diffuse.
fn probe_fresnel(f0:vec3<f32>,nv:f32,perceptual:f32)->vec3<f32> {
    let width=clamp(perceptual,.089,1.);
    let edge=1.-width;
    let a=min(edge*edge,exp2(-9.28*saturate(nv)))*edge+.0425-.0275*width;
    let scale=max(.00005,1.04-.572*width-1.04*a);
    let bias=max(.00005,.022*width-.04+1.04*a);
    let spec=saturate(dot(f0,vec3(50.*.33)));
    return clamp(f0*scale+vec3(spec*bias),vec3(0.),vec3(1.));
}

// Clear-sky light is cooler out of the solar aureole. Preserve each ray's
// luminance before the diffuse and glossy filters. No offsets at black.
fn open_sky_rgb(light: vec3<f32>, height: f32, blue: f32, dusk: f32, halo: f32) -> vec3<f32> {
    let daylight = vec3<f32>(0.52, 1.035, 1.61);
    let twilight = vec3<f32>(0.48, 1.07, 1.72);
    let shift = light * mix(daylight, twilight, dusk);
    let y = vec3<f32>(0.2126, 0.7152, 0.0722);
    let balanced = shift * (dot(light, y) / max(dot(shift, y), 1e-8));
    let clear = max(blue, 0.0);
    let gain = (1.0 - 0.94 * halo) * (0.44 + 0.56 * smoothstep(0.07, 0.62, height));
    return mix(light, balanced, gain * (1.0 - 0.48 * clear * clear));
}

// Plant communities and mineral veins are terrain-locked. The same
// pigment reaches the camera and a neighbour receiving indirect light.
fn valley_pigment(rgb: vec3<f32>, field: vec4<f32>, plant: vec4<f32>,
    biome: vec4<f32>, land: vec4<f32>, guild: vec4<f32>,
    stone: f32, permeability: f32) -> vec3<f32> {
    let wet = smoothstep(0.24, 0.78, 0.66 * plant.b + 0.37 * field.z + 0.23 * biome.w);
    let verdure = smoothstep(0.27, 0.78, plant.r + 0.29 * wet);
    let seep = max(guild.g, wet * (0.33 + 0.67 * verdure));
    let woodland = max(guild.r, smoothstep(0.12, 0.72, biome.x));
    // Blue-grey sage, olive in new growth and gold on the dry lee.
    let straw = mix(vec3(0.97, 1.02, 1.13), vec3(1.15, 1.07, 0.71), verdure);
    let herbs = mix(straw, vec3(0.51, 1.21, 0.73), seep);
    let wax = mix(herbs, vec3(0.59, 1.11, 1.25), guild.a);
    let humus = mix(wax, vec3(0.74, 0.94, 0.79), woodland);
    // Cool newly exposed stone, rusty edges and pale shingle at the toe.
    let rind = smoothstep(0.16, 0.71, land.w + 0.26 * biome.y);
    let rock = mix(vec3(0.82, 1.01, 1.23), vec3(1.19, 0.93, 0.77), rind);
    let pigment = mix(mix(humus, rock, stone), vec3(0.81, 1.04, 1.19), guild.b);
    let y = vec3(0.2126, 0.7152, 0.0722);
    let dyed = rgb * pigment;
    let balanced = dyed * clamp(dot(rgb, y) / max(1e-7, dot(dyed, y)), 0.82, 1.24);
    return min(vec3(0.96), mix(rgb, balanced, clamp(permeability, 0., 1.)));
}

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

// Parallel rays share an axis. Split the existing optical column into
// high, blue air and low aerosol, then weight source colours by extinction.
// The capped transmission is shared by land, mesh, water and surface film.
fn valley_air(view:vec3<f32>, path:f32, top:f32, vertical_scale:f32,
              sun_dir:vec3<f32>, key:vec3<f32>)->vec4<f32> {
    let span=2.0/max(vertical_scale,.0001);
    let scale_height=350.;
    let fall=abs(view.y)*path/scale_height;
    let column=exp(-top/scale_height)*(1.-exp(-fall))/max(.0001,fall);
    let low=mix(exp(-top/scale_height),column,smoothstep(.001,.012,fall));
    let dusk=1.-smoothstep(.15,.37,sun_dir.y);
    let aerosol=.0000118*low;
    let extinction=.0000067+aerosol;
    let optical=max(0.,path-185.)*extinction*(1.+.42*dusk);
    let trans=exp(-min(.34,optical)*smoothstep(80.,660.,span));

    // The dust carries warmer forward scatter at low sun, while the high
    // column stays cool across the valley. Cloud cover diffuses this split.
    let cloudy=smoothstep(.02,.08,key.b-key.r);
    let solar=pow(saturate(.5+.5*dot(view,sun_dir)),5.);
    let upper=mix(vec3(.109,.242,.517),vec3(.198,.209,.497),dusk);
    let lower=mix(vec3(.267,.243,.220),vec3(.409,.221,.206),dusk);
    let share=aerosol/extinction;
    let fill=mix(mix(upper,lower,share),vec3(.202,.246,.318),cloudy);
    let glow=key*solar*(.075+.29*share)*(1.+.68*dusk)*(1.-.81*cloudy);
    return vec4((fill+glow)*(1.-trans),trans);
}

// Plant communities and mineral veins are terrain-locked. The same
// pigment reaches the camera and a neighbour receiving indirect light.
fn valley_pigment(rgb: vec3<f32>, field: vec4<f32>, plant: vec4<f32>,
    biome: vec4<f32>, land: vec4<f32>, guild: vec4<f32>,
    stone: f32, permeability: f32) -> vec3<f32> {
    // Leeward grass stays green along draws. Only let open, grass-bearing
    // patches cure to ochre. Keep the bare soil between colonies visible.
    let draw = 0.46 * field.z + 0.32 * field.w + 0.22 * biome.w;
    let wet = smoothstep(0.24, 0.67, 0.61 * plant.b + 0.68 * draw);
    let verdure = smoothstep(0.17, 0.68, plant.r + 0.19 * wet);
    let seep = max(guild.g, wet * (0.26 + 0.74 * verdure));
    let woodland = max(guild.r, smoothstep(0.12, 0.72, biome.x));
    // Blue-grey sage, olive in new growth and gold on the dry lee.
    let straw = mix(vec3(0.97, 1.02, 1.13), vec3(1.23, 1.055, 0.60), verdure);
    let herbs = mix(straw, vec3(0.56, 1.17, 0.91), seep);
    let wax = mix(herbs, vec3(0.59, 1.11, 1.25), guild.a);
    let humus = mix(wax, vec3(0.74, 0.94, 0.79), woodland);
    // The iron field describes the parent rock across an entire basin.
    // Water cuts through the crust in gullies even on the iron-rich side.
    let wash = smoothstep(0.30, 0.73, draw + 0.17 * (1.0 - plant.w));
    let rind = smoothstep(0.25, 0.88, land.w + 0.16 * biome.y) * (1.0 - wash);
    let rock = mix(vec3(0.82, 1.01, 1.23), vec3(1.09, 0.98, 0.85), rind);
    let pigment = mix(mix(humus, rock, stone), vec3(0.81, 1.04, 1.19), guild.b);
    let y = vec3(0.2126, 0.7152, 0.0722);
    let dyed = rgb * pigment;
    let value = dot(rgb, y);
    let balanced = dyed * clamp(value / max(1e-7, dot(dyed, y)), 0.82, 1.24);
    // Mix exposed flint and living ground cover by area in linear light.
    // Both inherit the scan's value and fine relief. Multiplication alone
    // cannot give a red sandstone scan a blue-grey fracture face.
    let flint = stone * (1.0 - rind) * (0.51 + 0.28 * wash);
    let cover = (1.0 - stone) * (1.0 - guild.b)
        * max(0.43 * seep, woodland * (0.16 + 0.31 * wet));
    let leaf = mix(vec3(0.64, 1.13, 0.69), vec3(0.55, 1.15, 0.90), woodland);
    let mineral = vec3(0.74, 1.046, 1.305);
    let reflected = balanced * (1.0 - cover - flint) + value * (cover * leaf + flint * mineral);
    return min(vec3(0.96), mix(rgb, reflected, clamp(permeability, 0., 1.)));
}

// Service routes carry the same compacted fines and sorted aggregate in
// the camera and secondary rays. Inputs are the filtered layer 12 of the
// survey and linear TPBR (albedo, roughness). No dependence on live stamps.
struct ServiceRoute {
    distance_dm: vec2<f32>,
    age: vec2<f32>,
    lanes: vec2<f32>,
    run: f32,
    edge: f32,
    hard: f32,
    wear: f32,
};

fn service_route(work: vec4<f32>, support: f32, swale: f32, valley: f32,
    ragged: f32, remnant: f32) -> ServiceRoute {
    let d = (1. - work.rg) * 64.;
    let wear = clamp(.61*swale + .39*valley + .51*ragged, 0., 1.);
    let apron = 1. - mix(.48, .16, wear) * smoothstep(.43, 1., work.a);
    let age = vec2(apron, work.b) * support;
    let lanes = (1. - smoothstep(vec2(19.), vec2(49.), d + vec2(26.*ragged + 8.*(swale-.5)))) * age;
    let run = 1. - (1.-lanes.x)*(1.-lanes.y);
    let rims = smoothstep(vec2(22.), vec2(41.), d) * (1.-smoothstep(vec2(42.), vec2(62.), d)) * age;
    let stone = work.a * (1. + .75*ragged + .42*(swale-.5)) * support;
    let hard = smoothstep(.11, 1.14, stone) * remnant;
    return ServiceRoute(d, age, lanes, run, max(rims.x, rims.y), hard, wear);
}

struct ServiceBed {
    material: vec4<f32>,
    aggregate: f32,
    churn: f32,
};

fn service_bed(base: vec4<f32>, gravel: vec4<f32>, route: ServiceRoute,
    exposed: f32, chips: f32, grade: f32, decay: f32, ragged: f32,
    scraped: f32, floodplain: f32) -> ServiceBed {
    let run = route.run * exposed;
    let shoulder = route.edge * exposed * (1. - route.run*.61);
    let band = max(route.hard*(.38+.39*route.wear), run*.71) + .64*shoulder;
    let grit = clamp(min(1., band)*(.83+.35*chips+.65*ragged), 0., 1.)
        * (1.-.33*floodplain*(1.-route.run));
    let settled = clamp(.61*route.hard + .34*run, 0., 1.);
    let compact = base.rgb * mix(vec3(1.), vec3(.69,.66,.64), settled);

    // Dust retains the value variation of the soil below it. Gravel colour,
    // normal detail, occlusion and roughness share the exposed stone fraction.
    let value = min(.29, dot(base.rgb, vec3(.2126,.7152,.0722)));
    let soil = mix(vec3(1.22,.94,.68)*value, base.rgb, .28);
    let fines = mix(vec3(.055,.041,.030), vec3(.222,.154,.095), grade);
    let dust = mix(fines, soil, .58);
    let shale = mix(vec3(.78,.76,.74), vec3(.93,.83,.72), floodplain);
    let pallor = mix(vec3(.82,.71,.64), shale, route.hard);
    let fraction = clamp(.21+.45*chips+.29*shoulder-.15*run, .12, .91);
    let crushed = mix(dust, gravel.rgb*pallor, fraction) * (1.16-.46*decay);
    let aggregate = grit * fraction;
    let rough = mix(base.w, gravel.w, aggregate);

    // Scraped silt and dry, raised shoulders within the traffic envelope.
    let strip = clamp(.91*route.hard+.65*run+.49*shoulder, 0., 1.);
    let churn = strip * scraped;
    let tail = smoothstep(.15, .80, shoulder*(.81+.72*ragged)) * (1.-scraped);
    let load = mix(vec3(.84,.80,.77), vec3(.46,.51,.55), scraped);
    let rgb = mix(compact, crushed, grit) * mix(vec3(1.), load, strip) * (1.+.18*tail);
    return ServiceBed(vec4(rgb, rough-.09*churn+.08*tail), aggregate, churn);
}

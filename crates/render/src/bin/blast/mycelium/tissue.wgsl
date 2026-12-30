// Shadows, probes, fog, exposure and the scene's sun come from standard PBR.
// Positions below are in decimetres. A hull supplies its rest position instead
// of projecting onto moving armour in world space.
#import bevy_pbr::{
    forward_io::{VertexOutput, FragmentOutput},
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::{apply_pbr_lighting, main_pass_post_lighting_processing},
}
@group(#{MATERIAL_BIND_GROUP}) @binding(100) var<uniform> envelope: vec4<f32>;

// Two pairs of corners per z slice. All axes use the same smooth interpolation
// at lattice boundaries, even at negative local coordinates.
fn tissue_hash(p: vec4<u32>) -> vec4<f32> {
    // Keep fine pores distinct even at the far corner of a 1.6 km map.
    var a = (p ^ (p >> vec4(16u))) * vec4(0x7feb352du);
    a = (a ^ (a >> vec4(15u))) * vec4(0x846ca68bu);
    return vec4<f32>((a ^ (a >> vec4(16u))) & vec4(0xffffffu)) * (1. / 16777216.);
}
fn tissue_value(p: vec3<f32>) -> f32 {
    let cell = floor(p);
    let f = fract(p);
    let w = f*f*(3.-2.*f);
    let i = bitcast<vec3<u32>>(vec3<i32>(cell));
    let xstep = 374761393u;
    let ystep = 668265263u;
    let zstep = 2246822519u;
    let k = vec4(i.x*xstep+i.y*ystep+i.z*zstep) + vec4(0u,xstep,ystep,xstep+ystep);
    let z = mix(tissue_hash(k),tissue_hash(k+vec4(zstep)),vec4(w.z));
    let x = mix(z.xz,z.yw,vec2(w.x));
    return mix(x.x,x.y,w.y);
}
// Bump from the surface gradient of a scalar height. Derivatives of the
// displaced surface are in world space, so curved and mirrored rings need
// no tangent seam. A grazing triangle falls back to the interpolated normal.
fn pellicle_normal(n:vec3<f32>,x:vec3<f32>,y:vec3<f32>,dh:vec2<f32>) -> vec3<f32> {
    let u = cross(y,n);
    let v = cross(n,x);
    let det = dot(x,u);
    let gradient = (u*dh.x+v*dh.y)*
        (sign(det)/max(abs(det),max(1e-9,0.14*length(x)*length(y))));
    return normalize(n-gradient*inverseSqrt(1.+4.*dot(gradient,gradient)));
}

@fragment
fn fragment(in: VertexOutput,@builtin(front_facing) front:bool)->FragmentOutput {
    var p = pbr_input_from_standard_material(in,front);
    var at = in.world_position.xyz;
    var section = vec2(0.);
#ifdef VERTEX_UVS_A
    section = in.uv;
#ifdef VERTEX_UVS_B
    at = vec3(in.uv,in.uv_b.x);
    section = vec2(0.);
#endif
#endif
    at *= envelope.z;
    let px = max(length(dpdx(at)),length(dpdy(at)));
    let dx = dpdx(in.world_position.xyz);
    let dy = dpdy(in.world_position.xyz);
    let stain_weight = 1.-smoothstep(0.62,2.4,px);
    let wrinkle_weight = 1.-smoothstep(0.12,0.48,px);
    let pore_weight = 1.-smoothstep(0.016,0.086,px);
    let amber = envelope.x;
    // A low-frequency hydration pattern bends the young ribs and opens
    // shallow clefts. The narrow pores fade before they reach Nyquist.
    let spots = tissue_value(at*0.36)-0.5;
    let ridges = tissue_value(at.zxy*1.67+vec3(14.,7.,9.))-0.5;
    let pocks = tissue_value(at*8.3+vec3(9.,13.,2.))-0.5;
    let cracks = 1.-smoothstep(0.008,0.074,abs(ridges+0.31*spots));
    let pits = smoothstep(0.18,0.385,pocks+0.08*ridges);
    let coarse = spots*stain_weight;
    let curl = ridges*wrinkle_weight;
    let grain = pocks*pore_weight;
    let cleft = cracks*wrinkle_weight;
    let pore = pits*pore_weight;
    // The unsigned cross-section grows from the back of a real strand
    // toward both margins. It is identical across recycled batch edges.
    let u = section.x;
    let mantle = saturate(section.y*4.);
    let fed = smoothstep(0.74,1.34,section.y);
    let inside = 1.-smoothstep(0.54,1.,u);
    let wave = u*5.7+0.35*spots+0.16*ridges;
    let strand = wave*3.21+0.29*ridges;
    let thin = (1.-smoothstep(0.11,0.45,fwidth(wave)))*mantle*inside;
    let hair = (1.-smoothstep(0.11,0.45,fwidth(strand)))*mantle*inside*pore_weight;
    let flutes = 0.5-0.5*cos(wave*6.2831853);
    let down = 0.5+0.5*cos(strand*6.2831853);
    let rib = flutes*thin;
    let fibre = down*hair;
    let core = mantle*fed*(1.-smoothstep(0.04,0.33,u+0.15*coarse));
    let damp = saturate(amber+0.48*coarse+0.21*curl+0.18*core);
    let rough = 0.08*cleft+0.11*pore-0.18*damp+0.11*grain;
    let shade = saturate(1.-0.21*cleft-0.43*pore-0.11*rib);
    let stain = saturate(0.28+0.88*coarse+0.53*curl-0.23*core);
    let host = mix(vec3(1.04,1.02,0.94),vec3(0.66,0.41,0.30),stain);
    let pigment = p.material.base_color.rgb*host*(shade+0.22*grain+0.085*fibre);
    let glaze = vec3(0.99,0.63,0.21)*(0.44+0.43*damp);
    p.material.base_color = vec4(mix(pigment,glaze,0.34*core),p.material.base_color.a);
    p.material.perceptual_roughness = clamp(p.material.perceptual_roughness+rough,0.24,0.85);
    p.diffuse_occlusion = min(p.diffuse_occlusion,vec3(shade));
    p.specular_occlusion = min(p.specular_occlusion,shade);
    // Differentiate only unfiltered heights. Screen footprints modulate
    // each slope afterwards, avoiding undefined higher-order derivatives.
    let layers = vec4(0.31*spots, 0.73*ridges-0.16*cracks, 0.17*pocks-0.11*pits, 0.45*flutes);
    let weights = vec4(stain_weight,wrinkle_weight,pore_weight,thin);
    let dh = vec2(dot(dpdx(layers),weights),dot(dpdy(layers),weights))
        + 0.077*hair*vec2(dpdx(down),dpdy(down));
    p.N = pellicle_normal(p.N,dx,dy,dh*envelope.y);
    var out:FragmentOutput;
    out.color = main_pass_post_lighting_processing(p,apply_pbr_lighting(p));
    return out;
}

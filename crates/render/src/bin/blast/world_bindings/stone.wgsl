// Stable metre-scale projection for stationary rock. A blasted shell and its
// pristine owner share these coordinates, even across UV seams and rotations.
#import bevy_pbr::{
    forward_io::{VertexOutput, FragmentOutput},
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::{apply_pbr_lighting, main_pass_post_lighting_processing},
}

@group(#{MATERIAL_BIND_GROUP}) @binding(100) var rock_color: texture_2d<f32>;
@group(#{MATERIAL_BIND_GROUP}) @binding(101) var rock_repeat: sampler;
@group(#{MATERIAL_BIND_GROUP}) @binding(102) var rock_normal: texture_2d<f32>;
@group(#{MATERIAL_BIND_GROUP}) @binding(103) var rock_orm: texture_2d<f32>;
// .x is the number of repeats per metre. .y calibrates the scan in linear light.
@group(#{MATERIAL_BIND_GROUP}) @binding(104) var<uniform> rock_params: vec4<f32>;

struct Bed {
    color: vec3<f32>,
    gradient: vec3<f32>,
    ao_rough: vec2<f32>,
}

fn bed_at(p:vec3<f32>,u:vec3<f32>,v:vec3<f32>,offset:vec2<f32>)->Bed {
    let uv=vec2(dot(p,u),dot(p,v))+offset;
    let rgb=textureSample(rock_color,rock_repeat,uv).rgb;
    let xy=textureSample(rock_normal,rock_repeat,uv).rg*2.0-1.0;
    let orm=textureSample(rock_orm,rock_repeat,uv).rg;
    // BC5 stores XY. Recover the height gradient before blending axes
    // so a flat normal map leaves even a diagonal face exactly unchanged.
    let dz=sqrt(max(0.12,1.0-dot(xy,xy)));
    return Bed(rgb,(u*xy.x+v*xy.y)/dz,orm);
}

@fragment
fn fragment(in: VertexOutput,@builtin(front_facing) front:bool)->FragmentOutput {
    var p=pbr_input_from_standard_material(in,front);
    let n=p.N;
    let metres=in.world_position.xyz*0.1;
    // Horizontal strike and a shallow dip carried across adjacent owners.
    let x=vec3(0.93969262,0.0,0.34202014);
    let z=vec3(-0.34202014,0.0,0.93969262);
    let down=vec3(0.0,-1.0,0.0)-0.126*x+0.068*z;
    let plane=vec3(dot(n,x),n.y,dot(n,z));
    let s=plane*plane;
    let w=(s*s)/max(dot(s,s),0.0001);
    let q=metres*rock_params.x;
    let a=bed_at(q,z,down,vec2(0.0,0.0));
    let b=bed_at(q,x,z,vec2(0.32,0.71));
    let c=bed_at(q,x,down,vec2(0.63,0.05));
    let rgb=a.color*w.x+b.color*w.y+c.color*w.z;
    let orm=a.ao_rough*w.x+b.ao_rough*w.y+c.ao_rough*w.z;
    let detail=a.gradient*w.x+b.gradient*w.y+c.gradient*w.z;

    // Sample the broad mineral variation at a different orientation.
    // The primary albedo, relief and roughness all use the same footprints.
    let pale=textureSample(rock_color,rock_repeat,vec2(dot(q,0.69*x+0.73*z),
        dot(q,down+0.24*z-0.17*x))*0.368+vec2(0.19,0.38)).rgb;
    let lum=vec3(0.2126,0.7152,0.0722);
    let macro_gain=clamp(0.78+dot(pale,lum)*0.74,0.80,1.22);
    let gray=dot(rgb,lum);
    // Studio's granite finish, evaluated here in linear space. Preserve
    // the luminance variation of the scan and the authored cavity colours.
    let tint=(rgb*0.17+gray*vec3(0.76,0.81,0.91))*macro_gain*rock_params.y;
    p.material.base_color=vec4(p.material.base_color.rgb*tint,p.material.base_color.a);
    p.material.perceptual_roughness=clamp(p.material.perceptual_roughness*orm.y,0.52,0.98);
    p.diffuse_occlusion=min(p.diffuse_occlusion,vec3(orm.x));
    p.specular_occlusion=min(p.specular_occlusion,orm.x);
    let tangent=detail-n*dot(detail,n);
    p.N=normalize(n+rock_params.z*tangent);
    let lit=apply_pbr_lighting(p);
    var out:FragmentOutput;
    out.color=main_pass_post_lighting_processing(p,lit);
    return out;
}

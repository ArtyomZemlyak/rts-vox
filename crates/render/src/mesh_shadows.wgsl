// Pinned Bevy 0.19.1 GpuLights layout, without shader imports/defines.
// Array lengths are substituted from Bevy's public host constants.
struct MeshCascade { clip_from_world:mat4x4<f32>, texel_size:f32, far_bound:f32 };
struct MeshDirectionalLight {
    cascades:array<MeshCascade, $CASCADES>, color:vec4<f32>,
    direction_to_light:vec3<f32>, flags:u32,
    soft_shadow_size:f32, shadow_depth_bias:f32, shadow_normal_bias:f32, num_cascades:u32,
    cascades_overlap_proportion:f32, depth_texture_base_index:u32, decal_index:u32,
    sun_disk_angular_size:f32, sun_disk_intensity:f32,
};
struct MeshRectLight {
    color:vec4<f32>, position:vec3<f32>, width:f32,
    right:vec3<f32>, height:f32, up:vec3<f32>, range:f32,
};
struct MeshLights {
    directional_lights:array<MeshDirectionalLight, $DIRECTIONAL>,
    ambient_color:vec4<f32>, cluster_dimensions:vec4<u32>, cluster_factors:vec4<f32>,
    n_directional_lights:u32, spot_light_shadowmap_offset:i32,
    ambient_light_affects_lightmapped_meshes:u32, n_rect_lights:u32,
    rect_lights:array<MeshRectLight, $RECT>,
};
@group(0) @binding(9) var mesh_shadow_maps:texture_depth_2d_array;
@group(0) @binding(10) var mesh_shadow_sampler:sampler_comparison;
@group(0) @binding(11) var<uniform> mesh_lights:MeshLights;

// End of shared view shadow bindings.
const PCSS_DISK: array<vec2<f32>, 8> = array<vec2<f32>, 8>(
    vec2<f32>( 0.125, -0.375),
    vec2<f32>(-0.125,  0.375),
    vec2<f32>( 0.625,  0.125),
    vec2<f32>(-0.375, -0.625),
    vec2<f32>(-0.625,  0.625),
    vec2<f32>(-0.875, -0.125),
    vec2<f32>( 0.375,  0.875),
    vec2<f32>( 0.875, -0.875),
);

// Mood-aware effective solar angular tangent for orthographic blocker-search PCSS:
// Golden (~0.016), Dusk (~0.026), Overcast (~0.058).
fn pcss_sun_angular_tan()->f32 {
    let overcast_t=smoothstep(0.02,0.08,p.key_rgb.b-p.key_rgb.r);
    let dusk_t=1.0-smoothstep(0.18,0.36,p.sun.y);
    let clear_tan=mix(0.016,0.026,dusk_t);
    return mix(clear_tan,0.058,overcast_t);
}

// Castaño 2013, separable [1 3 4 3 1] PCF with orthographic PCSS blocker-search spread
// (1.0 texels at tight contact -> up to 3.25 texels on distant elevated penumbrae).
fn sample_cascade_pcf(uv:vec2<f32>,layer:i32,depth:f32,spread:f32,jitter:vec2<f32>)->f32 {
    let dims=vec2<f32>(textureDimensions(mesh_shadow_maps));
    let centre=uv*dims+vec2(0.5);
    let base=floor(centre)-vec2(0.5);
    let f=fract(centre);
    let w0=4.0-3.0*f;
    let w2=1.0+3.0*f;
    let offsets=array<vec2<f32>,3>((3.0-2.0*f)/w0-2.0,(3.0+f)/7.0,f/w2+2.0);
    let weights=array<vec2<f32>,3>(w0,vec2(7.0),w2);
    let c_off=vec2(offsets[1].x,offsets[1].y);
    var sum=0.0;
    for(var y=0u;y<3u;y++) {
        for(var x=0u;x<3u;x++) {
            let rel=vec2(offsets[x].x,offsets[y].y)-c_off;
            let at=(base+c_off+rel*spread+jitter)/dims;
            sum+=weights[x].x*weights[y].y*textureSampleCompareLevel(
                mesh_shadow_maps,mesh_shadow_sampler,at,layer,depth);
        }
    }
    return sum/144.0;
}

struct CascadeSample {
    visibility:f32,
    weight:f32,
};

fn mesh_cascade_shadow(
    light_id:u32,
    cascade_id:u32,
    pos:vec3<f32>,
    normal:vec3<f32>,
    px:vec2<f32>,
    crevice_occ:f32,
)->CascadeSample {
    let light=&mesh_lights.directional_lights[light_id];
    let cascade=&(*light).cascades[cascade_id];
    let ign=fract(52.9829189*fract(dot(px,vec2(0.06711056,0.00583715))));
    let openness=clamp(1.0-crevice_occ,0.0,1.0);
    let biased=pos+normal*((*light).shadow_normal_bias*(*cascade).texel_size)
        +(*light).direction_to_light*(*light).shadow_depth_bias;
    let clip=(*cascade).clip_from_world*vec4(biased,1.0);
    if clip.w<=0.0 {return CascadeSample(1.0,0.0);}
    let ndc=clip.xyz/clip.w;
    let uv=ndc.xy*vec2(0.5,-0.5)+vec2(0.5);
    if any(uv<vec2(0.0)) || any(uv>vec2(1.0)) || ndc.z<0.0 || ndc.z>1.0 {
        return CascadeSample(1.0,0.0);
    }
    let border_uv=min(min(uv.x,1.0-uv.x),min(uv.y,1.0-uv.y));
    let border_z=min(ndc.z,1.0-ndc.z);
    let weight=smoothstep(0.0,0.03,border_uv)*smoothstep(0.0,0.02,border_z);
    if weight<=0.0 {return CascadeSample(1.0,0.0);}

    let layer=i32((*light).depth_texture_base_index+cascade_id);
    let dims_f=vec2<f32>(textureDimensions(mesh_shadow_maps));
    let dims_i=vec2<i32>(dims_f);
    let hi=max(dims_i-vec2<i32>(1),vec2<i32>(0));

    // Orthographic cascade depth span in world units (never divides by perspective depth).
    let z_row=vec3<f32>(
        (*cascade).clip_from_world[0].z,
        (*cascade).clip_from_world[1].z,
        (*cascade).clip_from_world[2].z,
    );
    let cascade_depth_range=1.0/max(length(z_row),1e-6);
    let sun_tan=pcss_sun_angular_tan();
    let search_texels=clamp(sun_tan*220.0/max((*cascade).texel_size,0.02),2.0,10.0);

    // IGN-rotated 8-tap reverse-Z blocker search via textureLoad (zero extra samplers).
    let angle=ign*6.2831853;
    let cs=cos(angle);
    let sn=sin(angle);
    let centre_px=uv*dims_f;
    let blocker_eps=0.00025;
    var blocker_sum=0.0;
    var blocker_count=0.0;
    for(var k=0u;k<8u;k++) {
        let d=PCSS_DISK[k];
        let off=vec2<f32>(d.x*cs-d.y*sn,d.x*sn+d.y*cs)*search_texels;
        let tap_px=clamp(vec2<i32>(floor(centre_px+off)),vec2<i32>(0),hi);
        let sd=textureLoad(mesh_shadow_maps,tap_px,layer,0);
        if sd>ndc.z+blocker_eps {
            blocker_sum+=sd;
            blocker_count+=1.0;
        }
    }

    var raw_spread=1.0;
    if blocker_count>0.0 {
        let z_blocker=blocker_sum/blocker_count;
        let blocker_dist=max(z_blocker-ndc.z,0.0)*cascade_depth_range;
        let penumbra_texels=(blocker_dist*sun_tan)/max((*cascade).texel_size,0.01);
        raw_spread=clamp(1.0+penumbra_texels*(0.45+0.55*openness),1.0,3.25);
    }
    let spread=clamp(mix(1.0,raw_spread,0.80+0.20*ign),1.0,3.25);
    let jitter=vec2(cs,sn)*(0.32*min(spread-1.0,1.5));
    let receiver_z=min(ndc.z+0.25*(*cascade).texel_size*(spread-1.0)/max(cascade_depth_range,1.0),1.0);
    let visibility=sample_cascade_pcf(uv,layer,receiver_z,spread,jitter);
    return CascadeSample(visibility,weight);
}

fn shadow_direction(v:vec3<f32>)->vec3<f32> {
    return v*inverseSqrt(max(1e-12,dot(v,v)));
}
fn mesh_sun_visibility_soft(pos:vec3<f32>,normal:vec3<f32>,px:vec2<f32>,crevice_occ:f32)->f32 {
    // Two finite centre-ray points work for both orthographic and perspective
    // cameras, including projections whose far NDC point lies at infinity.
    let a=p.world_from_clip*vec4(0.0,0.0,1.0,1.0);
    let b=p.world_from_clip*vec4(0.0,0.0,0.5,1.0);
    let forward=shadow_direction(b.xyz/b.w-a.xyz/a.w);
    let view_depth=dot(pos-p.camera.xyz,forward);
    for(var l=0u;l<min(mesh_lights.n_directional_lights,$DIRECTIONALu);l++) {
        let light=&mesh_lights.directional_lights[l];
        if ((*light).flags&1u)==0u || dot((*light).direction_to_light,shadow_direction(p.sun.xyz))<0.99 {continue;}
        let count=min((*light).num_cascades,$CASCADESu);
        for(var i=0u;i<count;i++) {
            let far=(*light).cascades[i].far_bound;
            if view_depth>=far {continue;}
            let cur=mesh_cascade_shadow(l,i,pos,normal,px,crevice_occ);
            // Fall through to cascade i + 1 when receiver lies outside cascade i's tightened XY/Z box.
            if cur.weight<=0.0 {continue;}
            let near=(1.0-(*light).cascades_overlap_proportion)*far;
            let depth_t=select(0.0,clamp((view_depth-near)/max(far-near,0.0001),0.0,1.0),view_depth>=near);
            let cur_share=cur.weight*(1.0-depth_t);
            if cur_share<0.999 {
                for(var k=i+1u;k<count;k++) {
                    let next=mesh_cascade_shadow(l,k,pos,normal,px,crevice_occ);
                    if next.weight>0.0 {
                        return mix(next.visibility,cur.visibility,cur_share);
                    }
                }
            }
            return cur.visibility;
        }
    }
    return 1.0;
}
fn mesh_sun_visibility(pos:vec3<f32>,normal:vec3<f32>)->f32 {
    return mesh_sun_visibility_soft(pos,normal,pos.xz*10.0,0.25);
}

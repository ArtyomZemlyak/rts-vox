// Additional, depth-only casters for the PBR passes. Each strip is a
// single row in the survey. A sampled cap may recede with the live
// terrain, but no roof, loose chunk or tree can grow a new mountain.
@group(0) @binding(34) var range_ground_tex:texture_2d_array<f32>;

@vertex
fn terrain_cast(@builtin(vertex_index) v:u32,@builtin(instance_index) row:u32)
        -> @builtin(position) vec4<f32> {
    let ij=vec2(v>>1u,(row&65535u)+(v&1u));
    let size=vec2<f32>(textureDimensions(range_ground_tex,0));
    let xz=(vec2<f32>(ij)+0.5)/(size*p.survey_grid.xy);
    let sample=textureLoad(range_ground_tex,vec2<i32>(ij),0,0).ba;
    let surface=dot(round(sample*255.),vec2(1.,256.));
    let cell=min(vec2<u32>(xz/p.distant.z),vec2<u32>(p.distant.xy)-vec2(1u));
    let support=distant_word(cell,0u);
    let top=select(0.,f32(support.x>>16u),(support.x&65535u)==0u);
    let world=vec3(xz.x,min(top,surface)-3.0,xz.y);
    var light_id=0u;
    let sun_dir=shadow_direction(p.sun.xyz);
    for(var l=0u;l<min(mesh_lights.n_directional_lights,$DIRECTIONALu);l++) {
        let cand=&mesh_lights.directional_lights[l];
        if ((*cand).flags&1u)!=0u && dot((*cand).direction_to_light,sun_dir)>=0.99 {
            light_id=l;
            break;
        }
    }
    let light=&mesh_lights.directional_lights[light_id];
    let cascade=&(*light).cascades[row>>16u];
    var clip=(*cascade).clip_from_world*vec4(world,1.);
    // The camera near cascade frequently receives shade from a ridge
    // beyond its sun-facing plane. Keep that caster instead of clipping it.
    clip.z=min(clip.z,clip.w);
    return clip;
}

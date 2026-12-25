// Additional, depth-only casters for the PBR passes. Each strip is a
// single row in the survey. A sampled cap may recede with the live
// terrain, but no roof, loose chunk or tree can grow a new mountain.
// Conservative 2x2-min over `distant_mip` + bounded `-sun_dir` chord bias
// eliminates phantom self-shadowing across concave 2-4 m craters, while
// centrally symmetric opposite-ring convexity detection restores center
// 2x2-column support and damps `chord_t` on steep alpine crests and
// narrow `< 2.7 m` ridge fins.
@group(0) @binding(34) var range_ground_tex:texture_2d_array<f32>;
@group(0) @binding(41) var<storage, read> distant_mip:array<u32>;

fn cast_column_support(q:vec2<u32>)->u32 {
    var col_min=0u;
    for(var s=0u;s<4u;s++) {
        let w=distant_word(q,s);
        let b_s=w.x&0xffffu;
        let t_s=w.x>>16u;
        let body=w.y&0xfu;
        let cap=(w.y>>4u)&0xfu;
        if b_s<=col_min && t_s>col_min && body!=4u && body!=5u && cap!=4u && cap!=5u {
            col_min=t_s;
        } else {
            break;
        }
    }
    return col_min;
}

fn cast_opp_drop(center:u32,a:u32,b:u32)->u32 {
    if center>a && center>b {
        return min(center-a,center-b);
    }
    return 0u;
}

fn cast_mip_min(base:u32,width:u32,x:u32,z:u32)->u32 {
    return distant_mip[base+x+width*z]&0xffffu;
}

fn cast_mip_ring(base:u32,dims:vec2<u32>,c0:vec2<i32>,c1:vec2<i32>,raw_core:u32,edge:f32)->vec3<f32> {
    let max_c=vec2<i32>(dims)-vec2(1);
    let x0=u32(c0.x);let x1=u32(c1.x);
    let z0=u32(c0.y);let z1=u32(c1.y);
    let h00=cast_mip_min(base,dims.x,x0,z0);
    let h10=cast_mip_min(base,dims.x,x1,z0);
    let h01=cast_mip_min(base,dims.x,x0,z1);
    let h11=cast_mip_min(base,dims.x,x1,z1);
    let h_min=min(min(h00,h10),min(h01,h11));
    let h_max=max(max(h00,h10),max(h01,h11));
    let h_core=max(raw_core,h_min);
    let xm=u32(max(c0.x-1,0));
    let xp=u32(min(c1.x+1,max_c.x));
    let zm=u32(max(c0.y-1,0));
    let zp=u32(min(c1.y+1,max_c.y));
    let rx0=cast_mip_min(base,dims.x,xm,z0);
    let rx1=cast_mip_min(base,dims.x,xm,z1);
    let rx2=cast_mip_min(base,dims.x,xp,z0);
    let rx3=cast_mip_min(base,dims.x,xp,z1);
    let rz0=cast_mip_min(base,dims.x,x0,zm);
    let rz1=cast_mip_min(base,dims.x,x1,zm);
    let rz2=cast_mip_min(base,dims.x,x0,zp);
    let rz3=cast_mip_min(base,dims.x,x1,zp);
    let ring_min=min(h_min,min(min(min(rx0,rx1),min(rx2,rx3)),min(min(rz0,rz1),min(rz2,rz3))));
    let ring_max=max(max(h_max,h_core),max(max(max(rx0,rx1),max(rx2,rx3)),max(max(rz0,rz1),max(rz2,rz3))));

    var opp_drop=0u;
    let has_x1=c0.x>=1 && c1.x<max_c.x;
    let has_z1=c0.y>=1 && c1.y<max_c.y;
    if has_x1 {
        opp_drop=max(opp_drop,cast_opp_drop(h_core,rx0,rx3));
        opp_drop=max(opp_drop,cast_opp_drop(h_core,rx1,rx2));
    }
    if has_z1 {
        opp_drop=max(opp_drop,cast_opp_drop(h_core,rz0,rz3));
        opp_drop=max(opp_drop,cast_opp_drop(h_core,rz1,rz2));
    }
    if has_x1 && has_z1 {
        let rc00=cast_mip_min(base,dims.x,xm,zm);
        let rc11=cast_mip_min(base,dims.x,xp,zp);
        let rc01=cast_mip_min(base,dims.x,xm,zp);
        let rc10=cast_mip_min(base,dims.x,xp,zm);
        opp_drop=max(opp_drop,cast_opp_drop(h_core,rc00,rc11));
        opp_drop=max(opp_drop,cast_opp_drop(h_core,rc01,rc10));
    }
    let has_x2=c0.x>=2 && c1.x+2<=max_c.x;
    let has_z2=c0.y>=2 && c1.y+2<=max_c.y;
    if has_x2 {
        let xm2=u32(c0.x-2);
        let xp2=u32(c1.x+2);
        opp_drop=max(opp_drop,cast_opp_drop(h_core,cast_mip_min(base,dims.x,xm2,z0),cast_mip_min(base,dims.x,xp2,z1)));
        opp_drop=max(opp_drop,cast_opp_drop(h_core,cast_mip_min(base,dims.x,xm2,z1),cast_mip_min(base,dims.x,xp2,z0)));
    }
    if has_z2 {
        let zm2=u32(c0.y-2);
        let zp2=u32(c1.y+2);
        opp_drop=max(opp_drop,cast_opp_drop(h_core,cast_mip_min(base,dims.x,x0,zm2),cast_mip_min(base,dims.x,x1,zp2)));
        opp_drop=max(opp_drop,cast_opp_drop(h_core,cast_mip_min(base,dims.x,x1,zm2),cast_mip_min(base,dims.x,x0,zp2)));
    }
    if has_x2 && has_z2 {
        let xm2=u32(c0.x-2);
        let xp2=u32(c1.x+2);
        let zm2=u32(c0.y-2);
        let zp2=u32(c1.y+2);
        opp_drop=max(opp_drop,cast_opp_drop(h_core,cast_mip_min(base,dims.x,xm2,zm2),cast_mip_min(base,dims.x,xp2,zp2)));
        opp_drop=max(opp_drop,cast_opp_drop(h_core,cast_mip_min(base,dims.x,xm2,zp2),cast_mip_min(base,dims.x,xp2,zm2)));
    }
    let crest=smoothstep(0.5*edge,1.5*edge,f32(opp_drop));
    let h_eff=mix(f32(h_min),f32(h_core),crest);
    return vec3(h_eff,max(0.0,f32(ring_max)-f32(ring_min)),crest);
}

fn cast_conservative_relief(xz:vec2<f32>,survey_step:vec2<f32>)->vec3<f32> {
    let edge=max(p.distant.z,1.0);
    let cols=max(vec2<u32>(p.distant.xy),vec2(1u));
    let cols_i=vec2<i32>(cols);
    let d0=(cols+vec2(1u))>>vec2(1u);
    let d1=(d0+vec2(1u))>>vec2(1u);
    let d2=(d1+vec2(1u))>>vec2(1u);
    let d3=(d2+vec2(1u))>>vec2(1u);
    let d4=(d3+vec2(1u))>>vec2(1u);
    let d5=(d4+vec2(1u))>>vec2(1u);
    let n0=d0.x*d0.y;
    let total=n0+d1.x*d1.y+d2.x*d2.y+d3.x*d3.y+d4.x*d4.y+d5.x*d5.y;
    let has_mip=p.distant.w>=0.5 && arrayLength(&distant_mip)>=total;
    let step_s=max(survey_step.x,survey_step.y);
    if has_mip && step_s>2.5*(2.0*edge) && all(d1>=vec2(1u)) {
        let max_d1=vec2<i32>(d1)-vec2(1);
        let c0=clamp(vec2<i32>(floor(xz/(4.0*edge)-vec2(0.5))),vec2(0),max_d1);
        let c1=clamp(c0+vec2(1),vec2(0),max_d1);
        let max_d0=vec2<i32>(d0)-vec2(1);
        let q0=clamp(c0+c1,vec2(0),max_d0);
        let q1=clamp(c0+c1+vec2(1),vec2(0),max_d0);
        let raw_core=min(
            min(cast_mip_min(0u,d0.x,u32(q0.x),u32(q0.y)),cast_mip_min(0u,d0.x,u32(q1.x),u32(q0.y))),
            min(cast_mip_min(0u,d0.x,u32(q0.x),u32(q1.y)),cast_mip_min(0u,d0.x,u32(q1.x),u32(q1.y))),
        );
        return cast_mip_ring(n0,d1,c0,c1,raw_core,edge);
    }
    if has_mip && step_s>1.25*edge && all(d0>=vec2(1u)) {
        let max_d0=vec2<i32>(d0)-vec2(1);
        let c0=clamp(vec2<i32>(floor(xz/(2.0*edge)-vec2(0.5))),vec2(0),max_d0);
        let c1=clamp(c0+vec2(1),vec2(0),max_d0);
        let max_col=cols_i-vec2(1);
        let q0=clamp(c0+c1,vec2(0),max_col);
        let q1=clamp(c0+c1+vec2(1),vec2(0),max_col);
        let raw_core=min(
            min(cast_column_support(vec2<u32>(q0)),cast_column_support(vec2<u32>(vec2(q1.x,q0.y)))),
            min(cast_column_support(vec2<u32>(vec2(q0.x,q1.y))),cast_column_support(vec2<u32>(q1))),
        );
        return cast_mip_ring(0u,d0,c0,c1,raw_core,edge);
    }
    let coord=xz/edge-vec2(0.5);
    let max_c=cols_i-vec2(1);
    let c0=clamp(vec2<i32>(floor(coord)),vec2(0),max_c);
    let c1=clamp(c0+vec2(1),vec2(0),max_c);
    let h00=cast_column_support(vec2<u32>(c0));
    let h10=cast_column_support(vec2<u32>(vec2(c1.x,c0.y)));
    let h01=cast_column_support(vec2<u32>(vec2(c0.x,c1.y)));
    let h11=cast_column_support(vec2<u32>(c1));
    let h_min=min(min(h00,h10),min(h01,h11));
    let h_max=max(max(h00,h10),max(h01,h11));
    let xm=max(c0.x-1,0);let xp=min(c1.x+1,max_c.x);
    let zm=max(c0.y-1,0);let zp=min(c1.y+1,max_c.y);
    let rx0=cast_column_support(vec2<u32>(vec2(xm,c0.y)));
    let rx1=cast_column_support(vec2<u32>(vec2(xm,c1.y)));
    let rx2=cast_column_support(vec2<u32>(vec2(xp,c0.y)));
    let rx3=cast_column_support(vec2<u32>(vec2(xp,c1.y)));
    let rz0=cast_column_support(vec2<u32>(vec2(c0.x,zm)));
    let rz1=cast_column_support(vec2<u32>(vec2(c1.x,zm)));
    let rz2=cast_column_support(vec2<u32>(vec2(c0.x,zp)));
    let rz3=cast_column_support(vec2<u32>(vec2(c1.x,zp)));
    let ring_min=min(h_min,min(min(min(rx0,rx1),min(rx2,rx3)),min(min(rz0,rz1),min(rz2,rz3))));
    let ring_max=max(h_max,max(max(max(rx0,rx1),max(rx2,rx3)),max(max(rz0,rz1),max(rz2,rz3))));
    let qc=clamp(vec2<i32>(floor(xz/edge)),vec2(0),max_c);
    let h_core=max(cast_column_support(vec2<u32>(qc)),h_min);
    var opp_drop=0u;
    if qc.x>=1 && qc.x<max_c.x {
        opp_drop=max(opp_drop,cast_opp_drop(h_core,
            cast_column_support(vec2<u32>(vec2(qc.x-1,qc.y))),
            cast_column_support(vec2<u32>(vec2(qc.x+1,qc.y)))));
    }
    if qc.y>=1 && qc.y<max_c.y {
        opp_drop=max(opp_drop,cast_opp_drop(h_core,
            cast_column_support(vec2<u32>(vec2(qc.x,qc.y-1))),
            cast_column_support(vec2<u32>(vec2(qc.x,qc.y+1)))));
    }
    let crest=smoothstep(0.5*edge,1.5*edge,f32(opp_drop));
    let h_eff=mix(f32(h_min),f32(h_core),crest);
    return vec3(h_eff,max(0.0,f32(max(ring_max,h_core))-f32(ring_min)),crest);
}

@vertex
fn terrain_cast(@builtin(vertex_index) v:u32,@builtin(instance_index) row:u32)
        -> @builtin(position) vec4<f32> {
    let ij=vec2(v>>1u,(row&65535u)+(v&1u));
    let size=vec2<f32>(textureDimensions(range_ground_tex,0));
    let survey_step=vec2(1.0)/max(size*p.survey_grid.xy,vec2(1e-5));
    let xz=(vec2<f32>(ij)+0.5)*survey_step;
    let sample=textureLoad(range_ground_tex,vec2<i32>(ij),0,0).ba;
    let surface=dot(round(sample*255.),vec2(1.,256.));
    let relief=cast_conservative_relief(xz,survey_step);
    let top=min(relief.x,surface);
    let sun_dir=shadow_direction(p.sun.xyz);
    let sun_horiz=length(sun_dir.xz);
    let step_s=max(survey_step.x,survey_step.y);
    let eff_span=min(relief.y,3.0*step_s);
    let chord_t=min(
        (0.75*eff_span*step_s)/max(sun_dir.y*step_s+sun_horiz*eff_span,1e-3),
        1.15*step_s,
    )*(1.0-relief.z);
    let world=vec3(xz.x,top-3.0,xz.y)-sun_dir*chord_t;
    var light_id=0u;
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

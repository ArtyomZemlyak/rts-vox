// The depth fallback and the half grid see the same structures. Lookup
// coordinates move outwards with a new blast and roll upwards as its
// front stalls. Never change the position used for pressure or occlusion.
fn plume_eddies(world:vec3<f32>,source:vec3<f32>,offset:vec3<f32>,t:f32,age:f32,hot:bool)->vec2<f32> {
    let drift=p.world_quality.y;
    let near=1.0-smoothstep(220.,730.,t);
    let resolve=select(0.,near,hot && p.world_quality.z>1.5);
    let spread=1.0-exp(-max(age,0.)*4.6);
    let offset_flow=(world-source)*(.20*spread)+vec3(1.,8.,.3)*min(max(age,0.),1.8);
    let q=world-offset_flow*resolve;
    let cw=textureSampleLevel(curl_worley_3d,vfx_sampler,
        q*.011+offset+vec3(0.,-drift*.025,0.),0.).rg;
    let amount=max(.09*(1.0-smoothstep(95.,420.,t)),.34*resolve);
    if amount<.004 {return cw;}
    let fine=textureSampleLevel(curl_worley_3d,vfx_sampler,
        q*.027+offset*1.7+vec3(.37,-drift*.058,.71)+vec3(cw-.5,.0)*(.18*resolve),0.).rg;
    // Both channels are UNORM. Keep the product bounded while retaining
    // contrast in the small folds through the main heating interval.
    let baseline=mix(cw,vec2(.5),resolve*.68);
    return clamp(cw+(fine-baseline)*amount,vec2(0.),vec2(1.));
}
fn plume_contact(edge:f32,distance_left:f32)->f32 {
    return mix(.65,1.,smoothstep(0.,max(edge*.35,.35),distance_left));
}

// Share the ray step and the phase between the half-size volume and
// the full-resolution geometry fallback. Sampling every second pixel of
// the full-size interleave creates coherent lines across a bright lobe.
// Use the actual integration grid. Spend samples on the near heated front
// and leave at least twelve iterations for sparse-stride refinement.
fn plume_steps(px:vec2<i32>,edge:f32,span:f32,age:f32,far:f32,steam:bool)->vec2<f32> {
    let high=select(0.,1.,p.world_quality.z>1.5 && !steam);
    let resolve=high*(1.0-far)*(1.0-smoothstep(0.7,1.8,age));
    let stride=max(span/148.,edge*mix(0.95,1.55,far)*mix(1.,.44,resolve));
    let hp=vec2<f32>(vec2<u32>(px)>>vec2(1u));
    let phase=fract(52.9829189*fract(dot(hp,vec2(.06711056,.00583715))));
    return vec2(stride,phase*mix(.65,.38,resolve));
}

// Shared by the half-resolution pass and depth-discontinuity fallback.
// A negative density flags the original coarse skip (longer ray step).
fn cached_corner(base:u32,side:u32,q:vec3<i32>,cells:vec3<i32>)->DisplayCell {
    if any(q<vec3(0)) || any(q>=cells) {return DisplayCell(vec4(0.0),vec4(0.0));}
    let c=vec3<u32>(q);
    return display[base+c.x+side*(c.y+side*c.z)];
}

fn sample_display_smooth(pos_rel:vec3<f32>,edge:f32,cells:vec3<i32>,reg:GasRegionDraw)->DisplayCell {
    let side=reg.offsets.w;
    let base=reg.offsets.y;
    let gas_base=reg.offsets.x;
    let cell=pos_rel/edge;
    let nearest=clamp(vec3<i32>(floor(cell)),vec3(0),cells-vec3(1));
    let cached=side>0u && side<=64u && all(cells<=vec3(i32(side)));
    var probe:DisplayCell;
    if cached {
        probe=cached_corner(base,side,nearest,cells);
    } else {
        probe=display_cell_at(gas_base,nearest,reg.origin.w,reg.charge.z,reg.control.y,reg.weapon.x,reg.source.w);
    }
    if probe.detail.w<=0.001 {
        if (cached && probe.matter.w<0.1199) || !gas_may_show(field_at(gas_base,pos_rel/reg.origin.w)) {
            return DisplayCell(vec4(0.0),vec4(0.0,0.0,0.0,-1.0));
        }
    }
    let u=cell-vec3(0.5);
    let b=vec3<i32>(floor(u));
    let f=fract(u);
    let s=f*f*(vec3(3.0)-2.0*f);
    if !cached {
        // Unbounded display resolutions retain exact procedural samples.
        // Keep this expensive path out of the eight cached corner fetches.
        var matter=vec4(0.0);
        var detail=vec4(0.0);
        for(var k=0u;k<8u;k++) {
            let off=vec3<i32>(vec3(k&1u,(k>>1u)&1u,k>>2u));
            let q=b+off;
            if all(q>=vec3(0)) && all(q<cells) {
                let w=select(vec3(1.0)-s,s,off!=vec3(0));
                let sc=display_cell_at(gas_base,q,reg.origin.w,reg.charge.z,reg.control.y,reg.weapon.x,reg.source.w);
                matter+=sc.matter*(w.x*w.y*w.z);
                detail+=sc.detail*(w.x*w.y*w.z);
            }
        }
        return DisplayCell(matter,detail);
    }
    let c000=cached_corner(base,side,b+vec3(0,0,0),cells);
    let c100=cached_corner(base,side,b+vec3(1,0,0),cells);
    let c010=cached_corner(base,side,b+vec3(0,1,0),cells);
    let c110=cached_corner(base,side,b+vec3(1,1,0),cells);
    let c001=cached_corner(base,side,b+vec3(0,0,1),cells);
    let c101=cached_corner(base,side,b+vec3(1,0,1),cells);
    let c011=cached_corner(base,side,b+vec3(0,1,1),cells);
    let c111=cached_corner(base,side,b+vec3(1,1,1),cells);
    let max_d=max(max(max(c000.detail.w,c100.detail.w),max(c010.detail.w,c110.detail.w)),
                  max(max(c001.detail.w,c101.detail.w),max(c011.detail.w,c111.detail.w)));
    if max_d<=0.001 {return DisplayCell(vec4(0.0),vec4(0.0));}
    let m00 = mix(c000.matter, c100.matter, s.x);
    let m10 = mix(c010.matter, c110.matter, s.x);
    let m01 = mix(c001.matter, c101.matter, s.x);
    let m11 = mix(c011.matter, c111.matter, s.x);
    let matter = mix(mix(m00, m10, s.y), mix(m01, m11, s.y), s.z);

    let d00 = mix(c000.detail, c100.detail, s.x);
    let d10 = mix(c010.detail, c110.detail, s.x);
    let d01 = mix(c001.detail, c101.detail, s.x);
    let d11 = mix(c011.detail, c111.detail, s.x);
    var detail = mix(mix(d00, d10, s.y), mix(d01, d11, s.y), s.z);
    detail.w = clamp(detail.w, 0.0, 16.0);
    return DisplayCell(matter, detail);
}

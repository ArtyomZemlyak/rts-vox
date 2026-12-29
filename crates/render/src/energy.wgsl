// Massless presentation of the authoritative CPU projectile. Turbulence never
// steers a shot or causes damage. This module also validates on its own.
fn energy_hash(q:vec3<i32>)->f32 {
    var h=u32(q.x)*73856093u^u32(q.y)*19349663u^u32(q.z)*83492791u;
    h=(h^(h>>13u))*1274126177u;return f32(h&65535u)/65535.0;
}
fn energy_noise(v:vec3<f32>)->f32 {
    let q=vec3<i32>(floor(v));let a=fract(v);let f=a*a*(vec3(3.0)-2.0*a);
    return mix(mix(mix(energy_hash(q),energy_hash(q+vec3(1,0,0)),f.x),mix(energy_hash(q+vec3(0,1,0)),energy_hash(q+vec3(1,1,0)),f.x),f.y),
        mix(mix(energy_hash(q+vec3(0,0,1)),energy_hash(q+vec3(1,0,1)),f.x),mix(energy_hash(q+vec3(0,1,1)),energy_hash(q+vec3(1,1,1)),f.x),f.y),f.z);
}
fn energy_segment(ro:vec3<f32>,rd:vec3<f32>,a:vec3<f32>,b:vec3<f32>,limit:f32)->f32 {
    let v=b-a;let w=ro-a;let vv=max(dot(v,v),0.0001);let rv=dot(rd,v);
    let u=clamp((dot(v,w)-rv*dot(rd,w))/max(vv-rv*rv,0.0001),0.0,1.0);
    let t=clamp(dot(a+v*u-ro,rd),0.0,limit);
    return length(ro+rd*t-a-v*u);
}
fn energy_seg_bound(ro:vec3<f32>,rd:vec3<f32>,a:vec3<f32>,b:vec3<f32>,limit:f32)->f32 {
    let v=b-a;let vv=dot(v,v);
    if vv<=0.0001 {
        let t0=clamp(dot(a-ro,rd),0.0,limit);
        return length(ro+rd*t0-a);
    }
    let w=ro-a;let rv=dot(rd,v);let denom=vv-rv*rv;
    var u0=0.0;
    if denom>0.0001 {u0=clamp((dot(v,w)-rv*dot(rd,w))/denom,0.0,1.0);}
    let t1=clamp(dot(a+v*u0-ro,rd),0.0,limit);
    let u1=clamp(dot(ro+rd*t1-a,v)/vv,0.0,1.0);
    let t2=clamp(dot(a+v*u1-ro,rd),0.0,limit);
    let u2=clamp(dot(ro+rd*t2-a,v)/vv,0.0,1.0);
    return length(ro+rd*t2-(a+v*u2));
}
fn energy_unit(v:vec3<f32>,fallback:vec3<f32>)->vec3<f32> {
    let l2=dot(v,v);
    return select(fallback,v*inverseSqrt(max(l2,1e-10)),l2>1e-10);
}
fn energy_path(ro:vec3<f32>,rd:vec3<f32>,a:vec3<f32>,b:vec3<f32>,limit:f32,time:f32)->vec3<f32> {
    let d=energy_segment(ro,rd,a,b,limit);
    if d>8.0 {return vec3(0.0);}
    // Tight white-hot axial plasma core + chromatic outer cyan/violet corona.
    let axis_pulse=0.84+0.16*sin(time*22.0);
    var glow=vec3(1.45,1.85,2.35)*exp(-d*d*24.0)*axis_pulse
        +vec3(0.08,0.22,0.48)*exp(-d*d*0.55)
        +vec3(0.05,0.025,0.16)*exp(-d*d*0.18);
    var last=a;
    let direction=energy_unit(b-a,vec3(1.0,0.0,0.0));
    let ref_up=select(vec3(0.13,1.0,0.31),vec3(1.0,0.0,0.0),abs(direction.y)>0.92);
    let side=energy_unit(cross(direction,ref_up),vec3(0.0,0.0,1.0));
    let up=cross(side,direction);
    for(var j=1;j<=16;j++) {
        let u=f32(j)/16.0;let phase=f32(j)*5.13+time*13.0;
        let spread=sin(u*3.14159)*(0.8+1.3*abs(sin(phase*2.17)));
        let next=mix(a,b,u)+(side*sin(phase)+up*cos(phase*1.39))*spread;
        let s=energy_segment(ro,rd,last,next,limit);
        let pulse=0.78+0.22*sin(u*15.708-time*26.0);
        let flicker=(0.25+0.75*abs(sin(phase*0.71)))*(0.55+0.45*abs(sin(f32(j)*3.71)))*pulse;
        let s2=s*s;
        glow+=(vec3(3.4,3.8,4.6)*exp(-s2*135.0)
            +vec3(0.65,2.15,4.4)*exp(-s2*32.0)
            +vec3(0.16,0.24,0.88)*exp(-s2*2.6)
            +vec3(0.11,0.05,0.36)*exp(-s2*0.75))*flicker;
        if (j&3)==0 {
            let branch=next+(side*cos(phase*2.3)+up*sin(phase*3.1))*3.4-direction*2.0;
            let bs=energy_segment(ro,rd,next,branch,limit);
            let bs2=bs*bs;
            glow+=(vec3(1.1,1.5,2.4)*exp(-bs2*140.0)+vec3(0.32,0.55,1.55)*exp(-bs2*38.0))*flicker;
        }
        last=next;
    }
    return glow;
}
fn energy_ball(ro:vec3<f32>,rd:vec3<f32>,centre:vec3<f32>,radius:f32,limit:f32,time:f32)->vec3<f32> {
    let offset=ro-centre;let along=dot(offset,rd);let outer=radius*2.7;
    let h=along*along-dot(offset,offset)+outer*outer;
    if h<0.0 {return vec3(0.0);}
    let start=max(0.0,-along-sqrt(h));let end=min(limit,-along+sqrt(h));
    if end<=start {return vec3(0.0);}
    let dt=(end-start)/40.0;var result=vec3(0.0);
    let drift=vec3(time*1.7,-time*3.8,time*0.9);
    for(var i=0;i<40;i++) {
        let v=(ro+rd*(start+(f32(i)+0.5)*dt)-centre)/radius;
        let warp=vec3(energy_noise(v*2.3+drift),energy_noise(v*2.1-drift+17.0),energy_noise(v*2.7+drift.yzx+31.0))-vec3(0.5);
        let q=v+warp*0.85;let r=length(q);
        let n=energy_noise(q*4.9+drift*2.0);
        let pockets=energy_noise(q*3.2-drift.yzx);
        let q_core=q*vec3(0.78,1.2,1.0);
        let core=exp(-dot(q_core,q_core)*9.0)*(0.5+pockets);
        let q_pinch=q*vec3(0.95,1.35,1.15);
        let pulse=0.86+0.14*sin(r*7.5-time*18.0+q.y*3.0);
        let inner_core=exp(-dot(q_pinch,q_pinch)*24.0)*pulse;
        // Broken advected filaments with crisp white-hot axial ridges and cyan/violet corona.
        let skin=exp(-(r-1.08)*(r-1.08)*10.0);
        let filaments=exp(-abs(n-0.52)*95.0)*smoothstep(0.35,0.68,pockets)*skin;
        let haze=exp(-r*r*1.5)*0.027*(0.3+n);
        let corona=exp(-(r-1.38)*(r-1.38)*3.2)*0.022*(0.4+n);
        result+=(vec3(18.0,19.5,22.0)*inner_core
            +vec3(11.0,14.5,20.0)*core
            +vec3(6.5,11.0,20.0)*(filaments*filaments)
            +vec3(0.65,3.4,17.5)*filaments
            +vec3(0.10,0.42,2.05)*haze
            +vec3(0.42,0.14,1.85)*corona)*dt/radius;
    }
    return result;
}
// Annihilation bolt (ADR-285, ADR-289): the picture bends around the bolt
// and, for a moment, around the point it struck. Presentation only: displacement
// is bounded to physical 6-10 px scaled by projected world radius (`clip.w`),
// returning `(uv_offset.x, uv_offset.y, reverse_z_depth)` for depth-guarded sampling.
fn anni_warp_one_depth(uv:vec2<f32>,dims:vec2<f32>,e:EnergySource)->vec3<f32> {
    if e.weapon.x<1.5 || e.weapon.x>2.5 {return vec3(0.0);}
    var centre=vec3(0.0);var world_r=0.0;var px_cap=0.0;var uv_max=0.0;
    if e.energy.w>0.0 {
        centre=e.energy.xyz;
        world_r=max(e.energy.w*4.5,10.0);
        px_cap=6.0;
        uv_max=0.085;
    } else if e.control.z>0.5 {
        let age=e.control.y/60.0;
        if age<0.9 {
            centre=e.energy.xyz;
            world_r=12.0+age*46.0;
            px_cap=9.5*(1.0-age/0.9);
            uv_max=0.14;
        }
    }
    if px_cap<=0.0 {return vec3(0.0);}
    let clip=p.clip_from_world*vec4(centre,1.0);
    if clip.w<=0.0 {return vec3(0.0);}
    let v_scale=length(vec3(p.clip_from_world[0].y,p.clip_from_world[1].y,p.clip_from_world[2].y));
    let proj_r=0.5*world_r*v_scale/max(clip.w,1e-4);
    let radius=clamp(proj_r,0.012,uv_max);
    let cuv=vec2(clip.x/clip.w*0.5+0.5,0.5-clip.y/clip.w*0.5);
    let safe_dims=max(dims,vec2(1.0));
    let aspect=safe_dims.x/safe_dims.y;
    let d_iso=vec2((uv.x-cuv.x)*aspect,uv.y-cuv.y);
    let r=length(d_iso);
    if r>=radius || r<1e-4 {return vec3(0.0);}
    let ring=sin(r/radius*9.42-e.weapon.y*30.0)*0.5+0.5;
    let dist_scale=clamp(proj_r/0.065,0.35,1.05);
    let px_mag=min(px_cap*dist_scale,9.5)*(1.0-r/radius)*(0.6+0.4*ring);
    let off_uv=(d_iso/r)*px_mag/safe_dims;
    let src_depth=clamp(clip.z/clip.w,0.0,1.0);
    return vec3(off_uv.x,off_uv.y,src_depth);
}
fn anni_warp_one(uv:vec2<f32>,e:EnergySource)->vec2<f32> {
    return anni_warp_one_depth(uv,vec2(1920.0,1080.0),e).xy;
}
// Annihilation bolt (ADR-289): a dark elongated core that swallows the
// picture behind it, a cold violet rim, and after the strike a dark
// implosion that grows and fades. `x` is absorption, `y` the rim.
// x absorption, y luminous rim, z camera distance of the strongest absorber.
fn anni_core_one(ro:vec3<f32>,rd:vec3<f32>,limit:f32,e:EnergySource)->vec3<f32> {
    var out=vec3(0.0);let time=e.weapon.y;
    if e.beam.w>0.01 {
        // The charge: a small dark sphere growing at the muzzle.
        let r=0.5+e.beam.w*1.6;
        let d=energy_segment(ro,rd,e.beam.xyz,e.beam.xyz,limit);
        if d<3.2*r {
            let u0=(d-1.05*r)/max(0.3*r,1e-4);
            let opacity=(1.0-smoothstep(0.5*r,0.9*r,d))*e.beam.w;
            if opacity>out.x {out.x=opacity;out.z=clamp(dot(e.beam.xyz-ro,rd),0.,limit);}
            out.y=max(out.y,exp(-u0*u0)*e.beam.w);
        }
    }
    if e.energy.w>0.0 {
        // In flight: a capsule stretched along the way it goes.
        let r=e.energy.w*1.1;
        let dir=energy_unit(e.energy.xyz-e.beam.xyz,vec3(1.0,0.0,0.0));
        let half=r*2.4;
        let d=energy_segment(ro,rd,e.energy.xyz-dir*half,e.energy.xyz+dir*half,limit);
        if d<3.2*r {
            let pulse=0.85+0.15*sin(time*47.0);
            let u1=(d-1.1*r)/max(0.28*r,1e-4);
            let opacity=1.0-smoothstep(0.55*r*pulse,0.95*r*pulse,d);
            if opacity>out.x {out.x=opacity;out.z=clamp(dot(e.energy.xyz-ro,rd),0.,limit);}
            out.y=max(out.y,exp(-u1*u1));
        }
    }
    if e.control.z>0.5 && e.energy.w<=0.0 {
        // The strike: a dark sphere that swells and collapses in half a second.
        let age=e.control.y/60.0;
        if age<0.55 {
            let grow=sin(min(age/0.55,1.0)*3.14159);
            let r=2.8+10.6*grow;
            let closest_t=clamp(dot(e.energy.xyz-ro,rd),0.,limit);
            let local=ro+rd*closest_t-e.energy.xyz;
            let d=length(local);
            if d<1.8*r {
                let v=local/r;
                let drift=e.energy.xyz*.071+age*vec3(1.7,-1.2,2.1);
                let folds=energy_noise(v*1.65+drift);
                let threads=energy_noise(v*4.3-drift*.6+vec3(folds));
                let edge=d/r+.37*(folds-.5)+.19*(threads-.5);
                let filament=1.-smoothstep(.0,.23,abs(edge-1.04));
                let live=smoothstep(.35,.76,threads*.64+folds*.36);
                let opacity=(1.-smoothstep(.51,1.08,edge))*grow;
                if opacity>out.x {out.x=opacity;out.z=closest_t;}
                out.y=max(out.y,filament*live*live*grow*.54);
            }
        }
    }
    return out;
}
fn anni_sample_one(ro:vec3<f32>,rd:vec3<f32>,limit:f32,e:EnergySource)->vec2<f32> {
    if e.weapon.x<1.5 || e.weapon.x>2.5 {return vec2(0.);}
    let core=anni_core_one(ro,rd,limit,e);
    return vec2(core.x*.97,core.z);
}
// A torn ionised front outside the imploding core. March a bounded chord
// in world space with the same depth stop as the bolt. The air breaks
// open along lobes that follow the source, including at a grazing angle.
fn anni_front(ro:vec3<f32>,rd:vec3<f32>,centre:vec3<f32>,limit:f32,age:f32)->vec3<f32> {
    let radius=7.5+35.*(1.-exp(-3.2*age));
    let eye=centre-ro;
    let along=dot(eye,rd);
    let ortho=rd*along-eye;
    let bound=radius*1.34;
    let h=bound*bound-dot(ortho,ortho);
    if h<=0. {return vec3(0.);}
    let enter=max(0.,along-sqrt(h));
    let leave=min(limit,along+sqrt(h));
    if leave<=enter {return vec3(0.);}
    let seed=centre*.094;
    let drift=age*vec3(1.05,-1.65,.34);
    let step_len=(leave-enter)/12.;
    let start=(ortho+rd*(enter-along+.5*step_len))/radius;
    let step_dir=rd*(step_len/radius);
    var radiance=vec3(0.);
    for(var i=0;i<12;i++){
        let q=start+f32(i)*step_dir;
        // The breach spreads further across the ground than upwards.
        let v=q*vec3(1.,1.24,1.);
        let r=length(v);
        if r>=1.30 || r<=.26 {continue;}
        let curl=energy_noise(v*1.64+seed+drift);
        let flakes=energy_noise(v*4.8+seed.yzx-drift*.75+vec3(curl*1.4));
        let offset=r+.44*(curl-.5)+.23*(flakes-.5)-.81;
        let edge=1.-smoothstep(.0,.24,abs(offset));
        let veil=smoothstep(.33,.79,.43*curl+.57*flakes);
        let flow=veil*edge;
        radiance+=vec3(.46,.20,1.12)*flow*flow
                 +vec3(1.4,1.8,2.2)*flow*flow*flow*flow;
    }
    return radiance*(step_len/radius)*4.0*exp(-age*3.1)*(1.-smoothstep(.60,1.,age));
}

fn energy_effect_one(ro:vec3<f32>,rd:vec3<f32>,limit:f32,e:EnergySource)->vec3<f32> {
    if e.weapon.x<0.5 || e.weapon.x>2.5 {return vec3(0.0);}
    var colour=vec3(0.0);let time=e.weapon.y;
    if e.weapon.x>1.5 {
        // The annihilation bolt: the rim of the dark core, a thin cold
        // wake, and violet arcs at the strike (ADR-289).
        let core=anni_core_one(ro,rd,limit,e);
        colour+=vec3(2.2,0.9,5.5)*core.y*(0.7+0.3*sin(time*31.0));
        if e.energy.w>0.0 {
            let direction=energy_unit(e.energy.xyz-e.beam.xyz,vec3(1.0,0.0,0.0));
            let start=e.energy.xyz-direction*min(40.0,length(e.energy.xyz-e.beam.xyz));
            colour+=energy_path(ro,rd,start,e.energy.xyz,limit,time)*vec3(1.4,0.6,1.8)*0.35;
        }
        if e.control.z>0.5 && e.energy.w<=0.0 {
            let age=e.control.y/60.0;
            if age<1.0 {
                let centre=e.energy.xyz;
                let distance=energy_segment(ro,rd,centre,centre,limit);
                if distance<=68.0 {
                    let flash=exp(-age*18.)*exp(-distance*distance/138.);
                    colour+=vec3(3.2,2.25,5.5)*flash;
                    colour+=anni_front(ro,rd,centre,limit,age);
                    // Branches snap back to the impact at different times.
                    // Stable seeds from the actual impact keep volleys distinct.
                    if age<.63 && distance<54. {
                        let key=vec3<i32>(floor(centre*2.0));
                        for(var j=0;j<7;j++) {
                            let s=energy_hash(key+vec3(j*17,23,11));
                            let v=energy_hash(key+vec3(3,j*97,43));
                            let burn=age/(.23+.40*s);
                            if burn>=1. {continue;}
                            let a=f32(j)*2.39996+energy_hash(key)*6.28319+1.9*(v-.5);
                            let length_dm=(15.+21.*v)*(.65+.35*sin(3.14159*burn));
                            let heading=energy_unit(vec3(cos(a),1.21*s-.47,sin(a)),vec3(0.,1.,0.));
                            let start=centre+heading*mix(3.,.5,burn);
                            let tip=centre+heading*length_dm;
                            let falloff=exp(-2.2*burn)*(1.-smoothstep(.55,1.,burn));
                            colour+=energy_path(ro,rd,start,tip,limit,time+s*6.28)
                                    *vec3(.62,.44,.91)*falloff;
                        }
                    }
                }
            }
        }
        return colour;
    }
    if e.beam.w>0.01 {
        let charge=e.beam.w;
        if energy_segment(ro,rd,e.beam.xyz,e.beam.xyz,limit)<=max(16.0,2.7*(0.6+charge*2.5)) {
            colour+=energy_ball(ro,rd,e.beam.xyz,0.6+charge*2.5,limit,time)*charge;
            for(var j=0;j<3;j++) {
                let a=f32(j)*2.094+time*1.8;
                let feed=e.beam.xyz+vec3(-7.0,cos(a)*3.0,sin(a)*3.0);
                colour+=energy_path(ro,rd,feed,e.beam.xyz,limit,time+f32(j))*charge*0.28;
            }
        }
    }
    if e.energy.w>0.0 {
        let delta_bm=e.energy.xyz-e.beam.xyz;
        let len_bm=length(delta_bm);
        let direction=select(vec3(1.0,0.0,0.0),delta_bm/max(len_bm,0.0001),len_bm>0.0001);
        let start=e.energy.xyz-direction*min(80.0,len_bm);
        if energy_seg_bound(ro,rd,start,e.energy.xyz,limit)<=max(19.0,e.energy.w*4.7) {
            colour+=energy_ball(ro,rd,e.energy.xyz,e.energy.w*1.7,limit,time);
            for(var j=0;j<3;j++) {
                let phase=f32(j)*2.4+time*4.3;
                let reference=select(vec3(0.0,1.0,0.0),vec3(1.0,0.0,0.0),abs(direction.y)>0.95);
                let u=energy_unit(cross(direction,reference),vec3(0.0,0.0,1.0));
                let v=cross(direction,u);
                let tuft=e.energy.xyz-direction*min(len_bm,4.0+2.0*sin(phase*3.1))+
                    (u*sin(phase)+v*cos(phase*1.7))*3.6;
                colour+=energy_path(ro,rd,tuft,e.energy.xyz,limit,time+f32(j))*0.55;
            }
            // Finite luminous wake instead of a permanent muzzle-to-target beam.
            colour+=energy_path(ro,rd,start,e.energy.xyz,limit,time)*0.75;
        }
    }
    if e.control.z>0.5 {
        let age=e.control.y/60.0;
        if age<0.12 {
            let start=mix(e.beam.xyz,e.energy.xyz,0.55);
            colour+=energy_path(ro,rd,start,e.energy.xyz,limit,time)*(1.0-age/0.12)*0.5;
        }
        if age<0.7 {
            let centre=e.energy.xyz;
            if energy_segment(ro,rd,centre,centre,limit)<=82.0 {
                for(var j=0;j<11;j++) {
                    let a=f32(j)*2.39996+0.2*sin(f32(j)*9.7);
                    let spread=11.0+age*54.0+7.0*sin(f32(j)*7.13);
                    let end=centre+vec3(cos(a),0.25+0.6*abs(sin(a*3.0)),sin(a))*spread;
                    colour+=energy_path(ro,rd,centre,end,limit,time+f32(j))*exp(-age*7.0)*0.75;
                }
            }
        }
    }
    return colour;
}

// One-slot solo presentation and the bounded battle list share every effect.
fn solo_energy()->EnergySource {return EnergySource(p.energy,p.beam,p.weapon,p.control);}
fn anni_warp_depth(uv:vec2<f32>,dims:vec2<f32>)->vec3<f32> {
    let safe_dims=max(dims,vec2(1.0));
    let max_uv=vec2(10.0)/safe_dims;
    if p.energy_count.w<0.5 {
        let w=anni_warp_one_depth(uv,safe_dims,solo_energy());
        return vec3(clamp(w.xy,-max_uv,max_uv),w.z);
    }
    var warp=vec2(0.0);
    var front_depth=0.0;
    for(var i=0u;i<min(u32(p.energy_count.x),24u);i++) {
        let w=anni_warp_one_depth(uv,safe_dims,p.energy_sources[i]);
        if dot(w.xy,w.xy)>0.0 {
            warp+=w.xy;
            front_depth=max(front_depth,w.z);
        }
    }
    return vec3(clamp(warp,-max_uv,max_uv),front_depth);
}
fn anni_warp(uv:vec2<f32>)->vec2<f32> {
    return anni_warp_depth(uv,vec2(1920.0,1080.0)).xy;
}
fn anni_absorb_masked(ro:vec3<f32>,rd:vec3<f32>,limit:f32,vol_mask:u32)->vec2<f32> {
    if p.energy_count.w<0.5 {return anni_sample_one(ro,rd,limit,solo_energy());}
    let count=min(u32(p.energy_count.x),24u);
    var m=vol_mask&((1u<<count)-1u);
    var hit=vec2(0.);
    while m!=0u {
        let i=firstTrailingBit(m);
        m&=m-1u;
        let sample=anni_sample_one(ro,rd,limit,p.energy_sources[i]);
        if sample.x>hit.x || (sample.x==hit.x && sample.y<hit.y) {hit=sample;}
    }
    return hit;
}
fn anni_absorb(ro:vec3<f32>,rd:vec3<f32>,limit:f32)->f32 {
    return anni_absorb_masked(ro,rd,limit,0xffffffu).x;
}
fn energy_effect(ro:vec3<f32>,rd:vec3<f32>,limit:f32)->vec3<f32> {
    if p.energy_count.w<0.5 {return energy_effect_one(ro,rd,limit,solo_energy());}
    var light=vec3(0.0);
    for(var i=0u;i<min(u32(p.energy_count.x),24u);i++) {light+=energy_effect_one(ro,rd,limit,p.energy_sources[i]);}
    return light;
}
fn energy_effect_masked(ro:vec3<f32>,rd:vec3<f32>,limit:f32,vol_mask:u32)->vec3<f32> {
    if p.energy_count.w<0.5 {return energy_effect_one(ro,rd,limit,solo_energy());}
    let count=min(u32(p.energy_count.x),24u);
    var m=vol_mask&((1u<<count)-1u);
    var light=vec3(0.0);
    while m!=0u {
        let i=firstTrailingBit(m);
        m&=m-1u;
        light+=energy_effect_one(ro,rd,limit,p.energy_sources[i]);
    }
    return light;
}

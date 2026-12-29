// Quadratic cardinal B-spline of the live binary solid. One bit per
// coefficient, x fastest, then z, then y. F is positive outside, not an SDF.
fn earth(m:u32)->bool {return m==1u || (m>=6u && m<=9u) || m==11u || m==13u || m==14u;}
fn bw(t:f32)->vec3<f32> {return vec3(0.5*(1.0-t)*(1.0-t),0.5+t-t*t,0.5*t*t);}
fn dbw(t:f32)->vec3<f32> {return vec3(t-1.0,1.0-2.0*t,t);}
fn layer(bits:u32,x:vec3<f32>,z:vec3<f32>,dx:vec3<f32>,dz:vec3<f32>)->vec3<f32> {
    let a=vec3<f32>((vec3(bits)>>vec3(0u,1u,2u))&vec3(1u));
    let b=vec3<f32>((vec3(bits)>>vec3(3u,4u,5u))&vec3(1u));
    let c=vec3<f32>((vec3(bits)>>vec3(6u,7u,8u))&vec3(1u));
    let h=vec3(dot(a,x),dot(b,x),dot(c,x));
    return vec3(dot(a*z.x+b*z.y+c*z.z,dx),dot(h,dz),dot(h,z));
}
fn earth_field(u:vec3<f32>,bits:u32)->vec4<f32> {
    let x=bw(u.x);let z=bw(u.z);let y=bw(u.y);let dx=dbw(u.x);let dz=dbw(u.z);
    let a=layer(bits,x,z,dx,dz);
    let b=layer(bits>>9u,x,z,dx,dz);
    let c=layer(bits>>18u,x,z,dx,dz);
    let r=a*y.x+b*y.y+c*y.z;
    return vec4(-r.x,-dot(vec3(a.z,b.z,c.z),dbw(u.y)),-r.y,0.5-r.z);
}
// The wrapped physical row is contiguous except at lane zero and seven.
// Never carry a wrapped X word into the next row or across the world edge.
fn stencil_lanes(q:vec3<i32>,keep:u32)->u32 {
    let dims=vec3<u32>(p.terrain.xyz);
    let v=wrap_voxel(vec3<u32>(q),dims);
    var bits=0u;
    let lane=v.x&7u;
    for(var j=0u;j<9u;j++) {
        let yz=v.yz+vec2(j/3u,j%3u)+(dims.yz-vec2(1u));
        let row_yz=select(yz,yz-dims.yz,yz>=dims.yz);
        let w=select(row_yz,vec2(0u),row_yz==dims.yz);
        let row=(dims.x>>3u)*(w.x+dims.y*w.y);
        let word=terrain[row+(v.x>>3u)];
        var triplet=(word>>(((lane+7u)&7u)*4u))&4095u;
        if lane==0u {
            let prev=select(v.x,dims.x,v.x==0u)-1u;
            triplet=(terrain[row+(prev>>3u)]>>28u)|((word&255u)<<4u);
        } else if lane==7u {
            let next=select(v.x+1u,0u,v.x+1u==dims.x);
            triplet|=(terrain[row+(next>>3u)]&15u)<<8u;
        }
        var m=(vec3(triplet)>>vec3(0u,4u,8u))&vec3(15u);
        // A hidden owner is air for the whole volume kernel. Canopies
        // have an independent grid and can be replaced without a prop mask.
        let trees=any((m==vec3(4u)) | (m==vec3(5u)));
        if trees || (p.terrain.w>0.5 && any((m>=vec3(2u)) & (m<vec3(15u)))) {
            let at=q+vec3(-1,i32(j/3u)-1,i32(j%3u)-1);
            for(var i=0u;i<3u;i++) {
                if m[i]>=2u && m[i]<15u {
                    m[i]=visible_material(at+vec3(i32(i),0,0),m[i]);
                }
            }
        }
        let solid=vec3(earth(m.x),earth(m.y),earth(m.z));
        let barrier=(m!=vec3(0u)) & (m!=vec3(15u)) & !solid;
        if any(barrier) {
            let group=select(vec3(0u),vec3(1u,2u,4u),barrier);
            if (((group.x|group.y|group.z)<<(3u*j))&keep)!=0u {return 0x80000000u;}
        }
        let mask=select(vec3(0u),vec3(1u,2u,4u),solid);
        bits|=(mask.x|mask.y|mask.z)<<(3u*j);
    }
    return bits;
}
fn stencil(q:vec3<i32>)->u32 {
    return stencil_lanes(q,0x7ffffffu);
}
// At the surveyed map perimeter the last two rows have no 9x9 fit.
// Reuse the ordinary volume kernel, never a neighbour from the other
// end of the ring. At the last cell, shift the packed 3x3x3 by one
// and replicate the outermost coefficient. The DDA still ends at the
// physical boundary. A streaming cut is NOT a map perimeter.
fn perimeter_stencil(q:vec3<i32>,lo:vec3<f32>,hi:vec3<f32>)->u32 {
    let first=vec2<i32>(lo.xz);
    let last=vec2<i32>(hi.xz)-vec2(1);
    if any((q.xz-first<vec2(2)) & (first!=vec2(0))) ||
       any((last-q.xz<vec2(2)) & (hi.xz!=p.distant_bounds.xz)) {
        return 0x80000000u;
    }
    let c=clamp(q.xz,first+vec2(1),last-vec2(1));
    // A barrier in the discarded slice is outside the replicated
    // neighbourhood. Only veto smoothing on lanes that survive both axes.
    var keep=0x7ffffffu;
    if q.x<c.x {keep&=~0x4924924u;}
    if q.x>c.x {keep&=~0x1249249u;}
    if q.z<c.y {keep&=~0x70381c0u;}
    if q.z>c.y {keep&=~0x01c0e07u;}
    var b=stencil_lanes(vec3(c.x,q.y,c.y),keep);
    if b==0x80000000u {return b;}
    // X groups are triplets of bits, Z groups are triplets of rows.
    if q.x<c.x {b=((b&~0x4924924u)<<1u)|(b&0x1249249u);}
    if q.x>c.x {b=((b&~0x1249249u)>>1u)|(b&0x4924924u);}
    if q.z<c.y {b=((b&~0x70381c0u)<<3u)|(b&0x01c0e07u);}
    if q.z>c.y {b=((b&~0x01c0e07u)>>3u)|(b&0x70381c0u);}
    return b;
}
fn protected_cell(bits:u32)->bool {
    // Opposite empty neighbours of a solid (or vice versa) are a
    // one-cell cover (or slit). Don't dissolve the last physical cell.
    let different=select(bits,~bits,(bits&8192u)!=0u);
    return (different&0x5000u)==0x5000u || (different&0x10400u)==0x10400u ||
           (different&0x400010u)==0x400010u;
}
fn surface_code(q:vec3<i32>,u:vec3<f32>,bits:u32)->u32 {
    let x=bw(u.x);let y=bw(u.y);let z=bw(u.z);
    var left=bits;var best=0.0;var id=0u;
    while left!=0u {
        let i=firstTrailingBit(left);left&=left-1u;
        let weight=x[i%3u]*y[i/9u]*z[(i/3u)%3u];
        if weight>best {best=weight;id=i;}
    }
    let off=vec3<i32>(vec3(id%3u,id/9u,(id/3u)%3u))-vec3(1);
    // A replicated coefficient can win a tie exactly on the border.
    let first=vec3<i32>(p.terrain_origin.xyz);
    let last=first+vec3<i32>(p.terrain.xyz)-vec3(1);
    return packed_material(clamp(q+off,first,last)).y;
}
// Find the first entering root on a single closed voxel chord. The derivative
// bound is valid for binary coefficients because each 1-D difference is <=1.
fn cell_root(u:vec3<f32>,rd:vec3<f32>,span:f32,bits:u32)->f32 {
    let f0=earth_field(u,bits);
    if f0.w<=0.000002 {return 0.0;}
    let slope=dot(abs(rd),vec3(1.0));
    if f0.w>span*slope+0.00002 {return -1.0;}
    // Traverse dyadic subintervals front to back. A Lipschitz rejection
    // permits grazing and double crossings without an endpoint sign test.
    var start=0u;var width=128u;
    for(var n=0u;n<32u;n++) {
        let mid=span*(f32(start)+0.5*f32(width))/128.0;
        let fm=earth_field(u+rd*mid,bits).w;
        let radius=0.5*span*f32(width)/128.0;
        if fm<=slope*radius+0.00002 {
            if width>1u {width>>=1u;continue;}
            if fm<=0.000002 {return mid;}
            if earth_field(u+rd*(mid+radius),bits).w<=0.000002 {return mid+radius;}
        }
        start+=width;
        if start>=128u {return -1.0;}
        width=start & (0u-start);
    }
    // A long grazing interval may exhaust the local search. Check its
    // remaining bracket before delegating unresolved coverage to DDA.
    if earth_field(u+rd*span,bits).w>0.0 {return -1.0;}
    var a=span*f32(start)/128.0;var b=span;
    for(var i=0u;i<8u;i++) {
        let mid=0.5*(a+b);
        if earth_field(u+rd*mid,bits).w>0.0 {a=mid;} else {b=mid;}
    }
    return b;
}
const FIT_HEIGHT:u32=2697600u;
fn relief_at(q:vec2<u32>)->u32 {
    let v=wrap_voxel(vec3(q.x,u32(p.terrain_origin.y),q.y),vec3<u32>(p.terrain.xyz));
    return bricks[FIT_HEIGHT+v.x+u32(p.terrain.x)*v.z];
}
// FIT_HEIGHT is derived from physical columns and can outlive a mesh
// replacement or breach. Reject the coefficient at query time, using
// the same live mask as exact DDA. A missing sample sends the ray to
// the full volume, including any exposed ground below the owner.
fn visible_relief_at(q:vec2<u32>)->u32 {
    let col=relief_at(q);
    let m=(col>>16u)&15u;
    if p.terrain.w>0.5 && m>=6u {
        let top=vec3<i32>(i32(q.x),i32(col&65535u)-1,i32(q.y));
        let start=i32(p.terrain_origin.y);
        if top.y<start || top.y>=start+i32(p.terrain.y) || visible_material(top,m)==0u {return 0u;}
    }
    return col;
}
// A height fit represents an upper surface only. When entering a
// vaulted column from below we must hit the underside in the volume,
// even if an invisible rock or a skipped actor occupies the air gap.
fn fit_supported(q:vec3<i32>,dy:i32,solid:bool,actors:bool)->bool {
    if dy>=0 {return true;}
    if !solid {return false;}
    let below=q-vec3(0,1,0);
    let m=visible_material(below,packed_material(below).y);
    return m!=0u && (m!=15u || actors);
}
fn patch_field(u:vec3<f32>,h:mat3x3<f32>)->vec3<f32> {
    let x=bw(u.x);let z=bw(u.z);let row=h*z;
    return vec3(-dot(dbw(u.x),row),u.y-dot(x,row),-dot(x,h*dbw(u.z)));
}
// A column may only replace the upper interface. The full 3-D field
// remains responsible below that band and inside caves and vaults.
fn relief_root(q:vec3<i32>,u:vec3<f32>,rd:vec3<f32>,span:f32,centre:u32)->TerrainHit {
    let fallback=TerrainHit(-2.0,vec3(0.0),0u);
    var h:mat3x3<f32>;
    let y=i32(centre&65535u);
    var low=32.0;var high= -32.0;
    for(var k=0u;k<3u;k++) {
        for(var j=0u;j<3u;j++) {
            let code=visible_relief_at(vec2<u32>(q.xz)+vec2(j,k)-vec2(1u));
            let dy=i32(code&65535u)-y;
            if code==0u || abs(dy)>18 {return fallback;}
            let delta=f32(i32((code>>21u)&1023u)-512)/128.0;
            let v=f32(dy+y-q.y)+delta;
            low=min(low,v);high=max(high,v);h[k][j]=v;
        }
    }
    let code=((centre>>16u)&15u)|16u;
    return patch_hit(u,rd,span,h,low,high,code);
}
fn patch_hit(u:vec3<f32>,rd:vec3<f32>,span:f32,h:mat3x3<f32>,low:f32,high:f32,code:u32)->TerrainHit {
    let miss=TerrainHit(-1.0,vec3(0.0),0u);
    if high<min(u.y,u.y+rd.y*span) {return miss;}
    if low==high {
        if u.y>low && rd.y>=0.0 {return miss;}
        let t=select((low-u.y)/min(-1e-8,rd.y),0.0,u.y<=low);
        if t>span+0.00001 {return miss;}
        return TerrainHit(t,vec3(0.0,1.0,0.0),code);
    }
    var a=0.0;var b=span;
    let f0=patch_field(u,h);
    if f0.y<=0.00001 {b=0.0;}
    else {
        var bracketed=false;
        var fa=f0.y;
        var fb=0.0;
        if abs(rd.y)>=0.72 && span<=1.05 {
            let mid=span*0.5;
            let fm=patch_field(u+rd*mid,h).y;
            if fm<=0.0 {b=mid;fb=fm;bracketed=true;}
            else {
                let fe=patch_field(u+rd*span,h).y;
                if fe<=0.0 {a=mid;fa=fm;b=span;fb=fe;bracketed=true;}
            }
        } else {
            // Test four front-to-back quarters plus any interior Hermite minimum on grazing chords.
            var ta=0.0;
            var pa=f0;
            var dfa=dot(rd,vec3(pa.x,1.0,pa.z));
            for(var s=1u;s<=4u;s++) {
                let tb=span*(0.25*f32(s));
                let pb=patch_field(u+rd*tb,h);
                if pb.y<=0.0 {
                    a=ta;fa=pa.y;b=tb;fb=pb.y;bracketed=true;break;
                }
                let dfb=dot(rd,vec3(pb.x,1.0,pb.z));
                if dfa< -1e-5 && dfb>1e-5 {
                    let te=mix(ta,tb,clamp(dfa/(dfa-dfb),0.15,0.85));
                    let pe=patch_field(u+rd*te,h).y;
                    if pe<=0.0 {
                        a=ta;fa=pa.y;b=te;fb=pe;bracketed=true;break;
                    }
                }
                ta=tb;pa=pb;dfa=dfb;
            }
        }
        if !bracketed {return miss;}
        // 4-step bisection + 1-step clamped secant refinement halves patch_field
        // evaluations while improving root precision on smooth quadratic patches.
        for(var i=0u;i<4u;i++) {
            let t=0.5*(a+b);
            let ft=patch_field(u+rd*t,h).y;
            if ft>0.0 {a=t;fa=ft;} else {b=t;fb=ft;}
        }
        let denom=fa-fb;
        if denom>1e-6 {
            b=clamp(a+(b-a)*(fa/denom),a,b);
        }
    }
    let g=patch_field(u+rd*b,h);
    return TerrainHit(b,safe_direction(vec3(g.x,1.0,g.z)),code);
}
fn excavation_weight(pos:vec3<f32>)->f32 {
    if p.world_quality.x<0.5 || !local_contains(pos) || any(p.terrain.xz>vec2(1280.0)) {return 0.0;}
    let dims=vec3<u32>(p.terrain.xyz);
    let v=wrap_voxel(vec3<u32>(pos),dims);
    if (bricks[4361600u+(v.x>>3u)+(dims.x>>3u)*(v.z>>3u)]&0x8000u)==0u {return 0.0;}
    // A flat 9x9 height tile can still have mixed cut IDs. Evaluate
    // loss across the vertical interval as well as the floor and filter
    // independently of fit validity, including at the edge of a sky cut.
    // Clamp in world space *before* wrapping the physical storage slot.
    let x=bw(fract(pos.x));let z=bw(fract(pos.z));
    let lo=vec2<i32>(p.terrain_origin.xz);
    let hi=lo+vec2<i32>(dims.xz)-vec2(1);
    var sum=0.0;
    for(var i=0u;i<9u;i++) {
        let d=vec2<i32>(i32(i%3u)-1,i32(i/3u)-1);
        let at=vec2<u32>(clamp(vec2<i32>(pos.xz)+d,lo,hi));
        let q=wrap_voxel(vec3(at.x,u32(pos.y),at.y),dims);
        let w=bricks[1059200u+q.x+q.z*dims.x];
        if (w&0x100000u)!=0u {
            let delta=pos.y-f32(w&65535u);
            let gap=max(-delta,delta-f32(w>>21u));
            sum+=x[i%3u]*z[i/3u]*(1.-smoothstep(2.5,6.,gap));
        }
    }
    return smoothstep(0.0,0.82,sum);
}
fn trace_local(ro:vec3<f32>,rd:vec3<f32>,limit:f32,shadow:bool,actors:bool)->TerrainHit {
    if overview_only() {return TerrainHit(limit,vec3(0.,1.,0.),0u);}
    if p.world_quality.x<0.5 || any(p.terrain_origin.xyz<vec3(0.0)) || any((vec3<u32>(p.terrain_origin.xyz)&vec3(7u))!=vec3(0u)) || any((vec3<u32>(p.terrain.xyz)&vec3(7u))!=vec3(0u)) || any(p.terrain.xz>vec2(1280.0)) {return trace_local_voxel(ro,rd,limit,shadow,actors);}
    let inv=1.0/select(vec3(1e-30),rd,rd!=vec3(0.0));
    let lo=p.terrain_origin.xyz;
    let hi=lo+p.terrain.xyz;
    let aa=(lo-ro)*inv;
    let bb=(min(hi,vec3(hi.x,p.terrain_origin.w+2.0,hi.z))-ro)*inv;
    let a=min(aa,bb);let b=max(aa,bb);
    let end=min(limit,min(b.x,min(b.y,b.z)));
    var t=max(0.0,max(a.x,max(a.y,a.z)));
    var entering=a;
    var cache_xz=vec2<i32>(-999999);
    var cache_col=0u;
    var cache_state=0;
    var cache_h:mat3x3<f32>;
    var cache_low=0.0;
    var cache_high=0.0;
    for(var j=0u;j<1050u;j++) {
        if t>=end {break;}
        let pos=ro+rd*t;
        let qf=floor(pos+sign(rd)*0.00055);
        let q=vec3<i32>(qf);
        if any(qf<lo) || any(qf>=hi) {break;}
        let wrapped=wrap_voxel(vec3<u32>(q),vec3<u32>(p.terrain.xyz));
        let tile=bricks[4361600u+(wrapped.x>>3u)+(u32(p.terrain.x)>>3u)*(wrapped.z>>3u)];
        let ceiling=f32(select(tile&32767u,tile>>16u,actors));
        if qf.y>=ceiling {
            let bounds=floor(qf.xz/8.0)*8.0+select(vec2(0.0),vec2(8.0),rd.xz>vec2(0.0));
            let xz=select((bounds-ro.xz)*inv.xz,vec2(1e30),rd.xz==vec2(0.0));
            let y=select(1e30,(ceiling-ro.y)*inv.y,rd.y<0.0);
            let stop=min(y,min(xz.x,xz.y));
            entering=select(vec3(-1e30),vec3(xz.x,y,xz.y),vec3(xz.x,y,xz.y)<=vec3(stop+0.0001));
            t=max(t+0.0001,stop);
            continue;
        }
        let skip=brick_step(q);
        var low=qf;var high=qf+vec3(1.0);
        // Erode empty bounds by the full kernel support. Above the 3x3-tile
        // static ceiling no upper overhang exists, so the top face needs zero inset.
        let margin_lo=qf-skip.low;
        let margin_hi=skip.high-high;
        let margin_xz=min(margin_lo.xz,margin_hi.xz);
        let need_hi_y=select(2.0,0.0,skip.high.y>=ceiling);
        let border=vec3(margin_xz.x<1.0,false,margin_xz.y<1.0);
        let border_count=dot(select(vec3(0.0),vec3(1.0),border),vec3(1.0));
        let need_lo_y=select(3.0,12.0,border_count>0.5);
        let empty=skip.empty && margin_lo.y>=need_lo_y && margin_hi.y>=need_hi_y && border_count<=1.0;
        if empty {
            let inset_lo=select(vec3(1.0,need_lo_y,1.0),vec3(0.0),border);
            let inset_hi=select(vec3(1.0,need_hi_y,1.0),vec3(0.0),border);
            low=skip.low+inset_lo;high=skip.high-inset_hi;
        }
        let face=select(low,high,rd>vec3(0.0));
        let exit_t=select((face-ro)*inv,vec3(1e30),rd==vec3(0.0));
        let next=min(end,min(exit_t.x,min(exit_t.y,exit_t.z)));
        if !empty {
            let raw=packed_material(q).y;
            let m=visible_material(q,raw);
            let solid=m>0u && (m!=15u || actors);
            var bits=0x80000000u;
            let complete=qf.y<hi.y-2.0;
            if all(qf>=lo+vec3(2.0)) && all(qf.xz<hi.xz-vec2(2.0)) && (complete || p.distant.w>0.5) && (!solid || earth(m)) {
                if any(q.xz!=cache_xz) {
                    cache_xz=q.xz;
                    cache_col=visible_relief_at(vec2<u32>(q.xz));
                    cache_state=0;
                }
                let col=cache_col;
                let y0=i32(col&65535u);
                let dy=q.y-y0;
                var use_volume=true;
                if (col&0x80000000u)!=0u && dy>= -2 {
                    use_volume=false;
                    if solid {bits=0x80000000u;} else {bits=0u;}
                } else if col!=0u && abs(dy)<=14 && fit_supported(q,dy,solid,actors) {
                    let span_t=max(0.0,next-t);
                    let u0=clamp(pos-qf,vec3(0.0),vec3(1.0));
                    let rel_y=f32(dy)+u0.y;
                    let min_ray_y=min(rel_y,rel_y+rd.y*span_t);
                    var skipped_high=false;
                    if cache_state==0 {
                        // Fetch center (already loaded in `col`) + 4 cardinals first; when dy>3
                        // and the ray stays safely above center/cardinal heights, skip the 4 corner
                        // relief_at loads and patch/stencil work without caching an incomplete cell.
                        let v_c=f32(i32((col>>21u)&1023u)-512)/128.0;
                        let c_xm=visible_relief_at(vec2<u32>(q.xz+vec2(-1,0)));
                        let c_xp=visible_relief_at(vec2<u32>(q.xz+vec2(1,0)));
                        let c_zm=visible_relief_at(vec2<u32>(q.xz+vec2(0,-1)));
                        let c_zp=visible_relief_at(vec2<u32>(q.xz+vec2(0,1)));
                        let dy_xm=i32(c_xm&65535u)-y0;
                        let dy_xp=i32(c_xp&65535u)-y0;
                        let dy_zm=i32(c_zm&65535u)-y0;
                        let dy_zp=i32(c_zp&65535u)-y0;
                        if c_xm==0u || c_xp==0u || c_zm==0u || c_zp==0u ||
                           abs(dy_xm)>18 || abs(dy_xp)>18 || abs(dy_zm)>18 || abs(dy_zp)>18 {
                            cache_state= -1;
                        } else {
                            let v_xm=f32(dy_xm)+f32(i32((c_xm>>21u)&1023u)-512)/128.0;
                            let v_xp=f32(dy_xp)+f32(i32((c_xp>>21u)&1023u)-512)/128.0;
                            let v_zm=f32(dy_zm)+f32(i32((c_zm>>21u)&1023u)-512)/128.0;
                            let v_zp=f32(dy_zp)+f32(i32((c_zp>>21u)&1023u)-512)/128.0;
                            let card_high=max(v_c,max(max(v_xm,v_xp),max(v_zm,v_zp)));
                            // Quadratic B-spline side weights sum to <=1/2
                            // on each axis. All four unseen corners together
                            // contribute <=1/4, each below 18 + 512/128.
                            let fit_high=max(card_high,0.75*card_high+5.5);
                            if dy>3 && !solid && min_ray_y>fit_high {
                                skipped_high=true;
                                use_volume=false;
                                bits=0u;
                            } else {
                                let c_mm=visible_relief_at(vec2<u32>(q.xz+vec2(-1,-1)));
                                let c_pm=visible_relief_at(vec2<u32>(q.xz+vec2(1,-1)));
                                let c_mp=visible_relief_at(vec2<u32>(q.xz+vec2(-1,1)));
                                let c_pp=visible_relief_at(vec2<u32>(q.xz+vec2(1,1)));
                                let dy_mm=i32(c_mm&65535u)-y0;
                                let dy_pm=i32(c_pm&65535u)-y0;
                                let dy_mp=i32(c_mp&65535u)-y0;
                                let dy_pp=i32(c_pp&65535u)-y0;
                                if c_mm==0u || c_pm==0u || c_mp==0u || c_pp==0u ||
                                   abs(dy_mm)>18 || abs(dy_pm)>18 || abs(dy_mp)>18 || abs(dy_pp)>18 {
                                    cache_state= -1;
                                } else {
                                    let v_mm=f32(dy_mm)+f32(i32((c_mm>>21u)&1023u)-512)/128.0;
                                    let v_pm=f32(dy_pm)+f32(i32((c_pm>>21u)&1023u)-512)/128.0;
                                    let v_mp=f32(dy_mp)+f32(i32((c_mp>>21u)&1023u)-512)/128.0;
                                    let v_pp=f32(dy_pp)+f32(i32((c_pp>>21u)&1023u)-512)/128.0;
                                    cache_h=mat3x3<f32>(
                                        vec3(v_mm,v_zm,v_pm),
                                        vec3(v_xm,v_c,v_xp),
                                        vec3(v_mp,v_zp,v_pp),
                                    );
                                    let card_low=min(v_c,min(min(v_xm,v_xp),min(v_zm,v_zp)));
                                    let corn_low=min(min(v_mm,v_pm),min(v_mp,v_pp));
                                    let corn_high=max(max(v_mm,v_pm),max(v_mp,v_pp));
                                    cache_low=min(card_low,corn_low);
                                    cache_high=max(card_high,corn_high);
                                    cache_state=1;
                                }
                            }
                        }
                    }
                    if !skipped_high && cache_state>0 {
                        if cache_high>=min_ray_y {
                            let hit_code=((col>>16u)&15u)|16u;
                            let fitted=patch_hit(vec3(u0.x,rel_y,u0.z),rd,span_t,cache_h,cache_low,cache_high,hit_code);
                            if fitted.t>=0.0 {return TerrainHit(t+fitted.t,fitted.normal,fitted.material);}
                        }
                        use_volume=false;
                        bits=0u;
                    }
                }
                if complete && use_volume && (!shadow || t<=3.5) {bits=stencil(q);}
            } else if complete && qf.y>=lo.y+2.0 && p.distant.w>0.5 &&
                      p.survey_grid.x>0.0 && (!solid || earth(m)) && (!shadow || t<=3.5) {
                bits=perimeter_stencil(q,lo,hi);
            }
            if bits==0x80000000u || protected_cell(bits) || bits==0x7ffffffu || bits==0x3ffffu || bits==0x1ffu {
                if solid {
                    let axis=select(select(2u,1u,entering.y>=entering.z),0u,entering.x>=max(entering.y,entering.z));
                    var n=vec3(0.0);n[axis]=-sign(rd[axis]);
                    if j==0u && t==0.0 && !shadow {n=-rd;}
                    return TerrainHit(t,n,m);
                }
            } else if bits!=0u {
                let u=clamp(pos-qf,vec3(0.0),vec3(1.0));
                let root=cell_root(u,rd,max(0.0,next-t),bits);
                if root>=0.0 {
                    let point=clamp(u+rd*root,vec3(0.0),vec3(1.0));
                    let g=earth_field(point,bits).xyz;
                    if dot(g,g)<1e-8 {return TerrainHit(t+root,-rd,select(1u,m,solid));}
                    if shadow {return TerrainHit(t+root,safe_direction(g),1u);}
                    return TerrainHit(t+root,safe_direction(g),surface_code(q,point,bits)|16u);
                }
            }
        }
        entering=select(vec3(-1e30),exit_t,exit_t<=vec3(next+0.0001));
        t=max(t+0.0001,next);
    }
    return TerrainHit(limit,vec3(0.0,1.0,0.0),0u);
}

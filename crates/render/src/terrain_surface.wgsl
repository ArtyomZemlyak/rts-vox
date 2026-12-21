// Quadratic cardinal B-spline of the live binary solid. One bit per
// coefficient, x fastest, then z, then y. F is positive outside, not an SDF.
fn earth(m:u32)->bool {return m==1u || (m>=6u && m<=8u);}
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
fn stencil(q:vec3<i32>)->u32 {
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
        let m=(vec3(triplet)>>vec3(0u,4u,8u))&vec3(15u);
        let solid=vec3(earth(m.x),earth(m.y),earth(m.z));
        if any((m!=vec3(0u)) & (m!=vec3(15u)) & !solid) {return 0x80000000u;}
        let mask=select(vec3(0u),vec3(1u,2u,4u),solid);
        bits|=(mask.x|mask.y|mask.z)<<(3u*j);
    }
    return bits;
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
    return packed_material(q+off).y;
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
    var low=5.0;var high= -5.0;
    for(var k=0u;k<3u;k++) {
        for(var j=0u;j<3u;j++) {
            let code=relief_at(vec2<u32>(q.xz)+vec2(j,k)-vec2(1u));
            let dy=i32(code&65535u)-y;
            if code==0u || abs(dy)>10 {return fallback;}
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
        // Test in ray order, including an interior extremum on grazing chords.
        let mid=span*0.5;
        if patch_field(u+rd*mid,h).y<=0.0 {b=mid;}
        else if patch_field(u+rd*span,h).y<=0.0 {a=mid;}
        else {return miss;}
        for(var i=0u;i<8u;i++) {
            let t=0.5*(a+b);
            if patch_field(u+rd*t,h).y>0.0 {a=t;} else {b=t;}
        }
    }
    let g=patch_field(u+rd*b,h);
    return TerrainHit(b,safe_direction(vec3(g.x,1.0,g.z)),code);
}
fn excavation_weight(pos:vec3<f32>)->f32 {
    if p.world_quality.x<0.5 || !local_contains(pos) || any(p.terrain.xz>vec2(1280.0)) {return 0.0;}
    let dims=vec3<u32>(p.terrain.xyz);
    let v=wrap_voxel(vec3<u32>(pos),dims);
    let id=v.x+dims.x*v.z;
    let raw=bricks[1059200u+id];
    if abs(f32(raw&65535u)-pos.y)>4.0 {return 0.0;}
    if (bricks[FIT_HEIGHT+id]&0x80000000u)!=0u {
        return f32((raw>>20u)&1u);
    }
    // Feather the material break independently of the physical column ID.
    let x=bw(fract(pos.x));let z=bw(fract(pos.z));
    var sum=0.0;
    for(var i=0u;i<9u;i++) {
        let q=(v.xz+dims.xz+vec2(i%3u,i/3u)-vec2(1u))%dims.xz;
        let w=bricks[1059200u+q.x+q.y*dims.x];
        sum+=x[i%3u]*z[i/3u]*f32((w>>20u)&1u);
    }
    return smoothstep(0.0,0.82,sum);
}
fn trace_local(ro:vec3<f32>,rd:vec3<f32>,limit:f32,shadow:bool,actors:bool)->TerrainHit {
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
    for(var j=0u;j<1050u;j++) {
        if t>=end {break;}
        let pos=ro+rd*t;
        let qf=floor(pos+sign(rd)*0.00055);
        let q=vec3<i32>(qf);
        if any(qf<lo) || any(qf>=hi) {break;}
        let wrapped=wrap_voxel(vec3<u32>(q),vec3<u32>(p.terrain.xyz));
        let tile=bricks[4361600u+(wrapped.x>>3u)+(u32(p.terrain.x)>>3u)*(wrapped.z>>3u)];
        let ceiling=f32(select(tile&65535u,tile>>16u,actors));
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
        // Erode empty bounds by the full kernel support. On a single
        // exposed axis the other half-space contributes at most 1/2,
        // hence the open interior is still empty up to that face.
        let margin=min(qf-skip.low,skip.high-high);
        let border=margin<vec3(1.0);
        let empty=skip.empty && margin.y>=3.0 && dot(select(vec3(0.0),vec3(1.0),border),vec3(1.0))<=1.0;
        if empty {
            let inset=select(vec3(1.0,3.0,1.0),vec3(0.0),border);
            low=skip.low+inset;high=skip.high-inset;
        }
        let face=select(low,high,rd>vec3(0.0));
        let exit_t=select((face-ro)*inv,vec3(1e30),rd==vec3(0.0));
        let next=min(end,min(exit_t.x,min(exit_t.y,exit_t.z)));
        if !empty {
            let raw=packed_material(q).y;
            let m=visible_material(q,raw);
            let solid=m>0u && (m!=15u || actors);
            var bits=0x80000000u;
            if all(qf>=lo+vec3(2.0)) && all(qf<hi-vec3(2.0)) && (raw==0u || earth(raw)) {
                let col=relief_at(vec2<u32>(q.xz));
                let dy=q.y-i32(col&65535u);
                var use_volume=true;
                if (col&0x80000000u)!=0u && dy>= -2 {
                    use_volume=false;
                    if solid {bits=0x80000000u;} else {bits=0u;}
                } else if col!=0u && dy>= -3 && dy<=4 {
                    let fitted=relief_root(q,clamp(pos-qf,vec3(0.0),vec3(1.0)),rd,max(0.0,next-t),col);
                    if fitted.t>=0.0 {return TerrainHit(t+fitted.t,fitted.normal,fitted.material);}
                    use_volume=fitted.t< -1.5;
                    bits=0u;
                }
                if use_volume {bits=stencil(q);}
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

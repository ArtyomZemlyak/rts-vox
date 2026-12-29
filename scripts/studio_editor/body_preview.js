/* Intact VXM2 preview. Orthographic projection shares world depth, contact
 * shadows and selection with the physical editor. No per-triangle JS objects. */
"use strict";
function studioBodyPreview(source) {
  const cache=new Map(), charts=new Map();
  const turnX=[1,0,-1,0],turnZ=[0,1,0,-1];
  const stride=11;
  let scratch=new Float32Array(0), last=null;
  function bytes(s) {
    if(typeof Uint8Array.fromBase64==="function") return Uint8Array.fromBase64(s);
    const raw=atob(s), out=new Uint8Array(raw.length);
    for(let i=0;i<raw.length;i++) out[i]=raw.charCodeAt(i);
    return out;
  }
  function oct(target,at,x,y) {
    const z=1-Math.abs(x)-Math.abs(y), fold=Math.max(0,-z);
    x+=x<0?fold:-fold; y+=y<0?fold:-fold;
    const k=127/Math.sqrt(x*x+y*y+z*z);
    target[at]=Math.round(x*k);target[at+1]=Math.round(y*k);target[at+2]=Math.round(z*k);
  }
  function decode(id) {
    if(cache.has(id)) return cache.get(id);
    const src=source.meshes[id], v=bytes(src.vertices), n=v.length/14;
    const count=src.counts.reduce((a,b)=>a+b,0);
    if(!Number.isInteger(n)||n<3||n>500000||count<1||count>500000) throw Error("VXM2 extent");
    const xyz=new Uint16Array(n*3), st=new Float32Array(n*2), frame=new Int8Array(n*9);
    const [u,w,du,dw]=src.uv;
    for(let i=0,p=0,k=0;i<n;i++,p+=14,k+=9) {
      xyz[i*3]=v[p]|v[p+1]<<8;xyz[i*3+1]=v[p+2]|v[p+3]<<8;xyz[i*3+2]=v[p+4]|v[p+5]<<8;
      st[i*2]=u+du*(v[p+6]|v[p+7]<<8)/65535;
      st[i*2+1]=w+dw*(v[p+8]|v[p+9]<<8)/65535;
      oct(frame,k,v[p+10]/127.5-1,v[p+11]/127.5-1);
      oct(frame,k+3,v[p+12]/63.5-1,(v[p+13]&127)/63.5-1);
      const h=v[p+13]&128?-1/127:1/127;
      for(let j=0;j<3;j++) {
        const a=(j+1)%3+k, b=(j+2)%3+k;
        frame[k+6+j]=Math.max(-127,Math.min(127,Math.round(h*(frame[a]*frame[b+3]-frame[b]*frame[a+3]))));
      }
    }
    const packed=bytes(src.indices), indices=n>65535?new Uint32Array(count*3):new Uint16Array(count*3);
    let pos=0, current=0;
    for(let i=0;i<indices.length;i++) {
      let shift=0,value=0,b;
      do {
        if(pos>=packed.length || shift>14) throw Error("VXM2 index data");
        b=packed[pos++]; value|=(b&127)<<shift; shift+=7;
      } while(b&128);
      current+=(value>>>1)^-(value&1);
      if(current<0||current>=n) throw Error("VXM2 index range");
      indices[i]=current;
    }
    if(pos!==packed.length) throw Error("VXM2 trailing bytes");
    const result={xyz,st,frame,n,indices,counts:src.counts};
    cache.set(id,result);
    return result;
  }
  function atlas(id) {
    if(!charts.has(id)) {
      const {side,pixels}=source.atlases[id], tex=bytes(pixels);
      if(tex.length!==4*side*side) throw Error("VXM2 atlas");
      charts.set(id,{side,tex});
    }
    return charts.get(id);
  }
  function place(objects,p,index,base,size) {
    const body=source.models[p.id+"/"+p.variant+"/"+p.scale];
    if(!body) return false;
    const counts=source.meshes[body[0]].counts;
    objects.push({body,index,base,size,yaw:p.yaw,enemy:p.allied===false,veil:!!(counts[2]+counts[3])});
    return true;
  }
  // Project each source vertex once. Translation is deliberately late so
  // repeated placements with the same angle and pitch share this work.
  function project(cam,mesh,item,sun) {
    const [w,h,d]=item.size, yaw=item.yaw;
    if(last && last.cam===cam && last.mesh===mesh && last.yaw===yaw &&
       last.w===w && last.h===h && last.d===d && last.sun===sun) return;
    last={cam,mesh,yaw,w,h,d,sun};
    const {x,y,z}=cam, {xyz,frame,n}=mesh;
    const c=turnX[yaw],s=turnZ[yaw];
    const lx=-.79, ly=1., lz=.51;
    const hx=lx+1.372*x[2],hy=ly+1.372*y[2],hz=lz+1.372*z[2];
    const inv=1/(Math.hypot(hx,hy,hz)||1);
    const ax=(lx*c+lz*s)/174.25, ay=ly/174.25, az=(lz*c-lx*s)/174.25;
    const bx=(hx*c+hz*s)*inv/127,by=hy*inv/127,bz=(hz*c-hx*s)*inv/127;
    const vx=(x[2]*c+z[2]*s)/127,vy=y[2]/127,vz=(z[2]*c-x[2]*s)/127;
    if(scratch.length<n*stride) scratch=new Float32Array(n*stride);
    const out=scratch;
    for(let i=0,k=0,q=0,f=0;i<n;++i,k+=stride,q+=3,f+=9) {
      const X=(c*xyz[q]-s*xyz[q+2]+(c-s<0?65535:0))*w/65535;
      const Y=xyz[q+1]*h/65535;
      const Z=(s*xyz[q]+c*xyz[q+2]+(s+c<0?65535:0))*d/65535;
      out[k]=x[0]*X+y[0]*Y+z[0]*Z;
      out[k+1]=x[1]*X+y[1]*Y+z[1]*Z;
      out[k+2]=x[2]*X+y[2]*Y+z[2]*Z;
      if(sun) continue;
      for(let j=0;j<3;j++) {
        const a=f+j*3,nx=frame[a],ny=frame[a+1],nz=frame[a+2];
        out[k+3+j]=ax*nx+ay*ny+az*nz;
        out[k+6+j]=bx*nx+by*ny+bz*nz;
      }
      out[k+9]=frame[f+1]/127;
      out[k+10]=vx*frame[f]+vy*frame[f+1]+vz*frame[f+2];
    }
  }
  // Signed BC5 detail response, and a compact GGX highlight table.
  const tangent=new Float32Array(256), bitangent=new Float32Array(256), normal=new Float32Array(256);
  const slope=x=>Math.sign(x)*x*x/49;
  const highlights=new Float32Array(8*256);
  for(let i=0;i<256;i++) {
    tangent[i]=slope((i>>4)-8);bitangent[i]=slope((i&15)-8);
    normal[i]=Math.sqrt(Math.max(0,1-tangent[i]**2-bitangent[i]**2));
    for(let r=0;r<8;r++) {
      const a2=Math.max(.009,(r/7)**4);
      const den=(i/255)**2*(a2-1)+1;
      highlights[256*r+i]=Math.min(1.52,.076*a2/(den*den));
    }
  }

  function draw(buf,cam,item,sun=false,veil=false) {
    const {pixels,owners,w,h,depth}=buf, {body,index,size,base,enemy}=item;
    const [ox,oy,oz]=cam.project(base[0],base[1],base[2]);
    // Reject invisible placements before unpacking large off-screen hulls.
    for(let axis=0;axis<2;axis++) {
      const a=cam.x[axis]*size[0],b=cam.y[axis]*size[1],c=cam.z[axis]*size[2];
      const offset=axis?oy:ox;
      if(offset+Math.max(a,0)+Math.max(b,0)+Math.max(c,0)<0 ||
         offset+Math.min(a,0)+Math.min(b,0)+Math.min(c,0)>=(axis?h:w)) return;
    }
    const mesh=decode(body[0]), {indices,counts,st}=mesh;
    project(cam,mesh,item,sun);
    const q=scratch, image=sun||veil?null:atlas(body[1]);
    const side=image?.side||0, tex=image?.tex;
    let start=veil ? (counts[0]+counts[1])*3 : 0;
    for(let group=veil?2:0;group<(veil?4:2);group++) {
      // Same linear component weights as witness::body_tint, in display space.
      const tr=group&1?(enemy?.694:.410):1;
      const tg=group&1?(enemy?.445:.584):1;
      const tb=group&1?(enemy?.381:.665):1;
      const limit=start+3*counts[group];
      for(let t=start;t<limit;t+=3) {
        const ia=indices[t],ib=indices[t+1],ic=indices[t+2];
        const a=ia*stride,b=ib*stride,c=ic*stride;
        const ax=q[a]+ox,ay=q[a+1]+oy;
        const ux=q[b]-q[a],uy=q[b+1]-q[a+1],vx=q[c]-q[a],vy=q[c+1]-q[a+1];
        const det=ux*vy-uy*vx;
        if(det>=-1.e-7) continue;
        const left=Math.max(0,Math.ceil(ax+Math.min(0,ux,vx)-.5));
        const right=Math.min(w-1,Math.floor(ax+Math.max(0,ux,vx)-.5));
        if(left>right) continue;
        const top=Math.max(0,Math.ceil(ay+Math.min(0,uy,vy)-.5));
        const bottom=Math.min(h-1,Math.floor(ay+Math.max(0,uy,vy)-.5));
        if(top>bottom) continue;
        const du=vy/det,dv=-uy/det,az=oz+q[a+2];
        const uz=q[b+2]-q[a+2],vz=q[c+2]-q[a+2];
        for(let j=top;j<=bottom;j++) {
          let u=(left+.5-ax)*du-(j+.5-ay)*vx/det;
          let v=(left+.5-ax)*dv+(j+.5-ay)*ux/det;
          for(let x=left,pixel=j*w+left;x<=right;x++,pixel++,u+=du,v+=dv) {
            const f=1.-u-v;
            if(u<-.000001||v<-.000001||f<-.000001) continue;
            const z=az+u*uz+v*vz;
            if(z<=depth[pixel]) continue;
            if(sun) { depth[pixel]=z;continue; }
            const dst=4*pixel;
            if(veil) {
              // A thin edge response, deliberately outside the opaque depth
              // and shadow passes. Preserve the machine visible underneath.
              const dot=f*q[a+10]+u*q[b+10]+v*q[c+10];
              const fresnel=1-Math.max(0,Math.min(1,dot));
              const alpha=.055+.5*fresnel**3;
              pixels[dst]=pixels[dst]*(1-alpha)+alpha*83;
              pixels[dst+1]=pixels[dst+1]*(1-alpha)+alpha*186;
              pixels[dst+2]=pixels[dst+2]*(1-alpha)+alpha*231;
              pixels[dst+3]+=alpha*(255-pixels[dst+3]);
              continue;
            }
            const tu=f*st[ia*2]+u*st[ib*2]+v*st[ic*2];
            const tv=f*st[ia*2+1]+u*st[ib*2+1]+v*st[ic*2+1];
            const at=4*(Math.floor((tv-Math.floor(tv))*side)*side+Math.floor((tu-Math.floor(tu))*side));
            const rgb=tex[at]+256*tex[at+1], rm=tex[at+2], bump=tex[at+3];
            const metal=((rm>>2)&7)/7, emission=(rm&3)/3;
            const nx=tangent[bump], ny=bitangent[bump], nz=normal[bump];
            const dl=nz*(f*q[a+3]+u*q[b+3]+v*q[c+3])
                +nx*(f*q[a+4]+u*q[b+4]+v*q[c+4])+ny*(f*q[a+5]+u*q[b+5]+v*q[c+5]);
            const nh=nz*(f*q[a+6]+u*q[b+6]+v*q[c+6])
                +nx*(f*q[a+7]+u*q[b+7]+v*q[c+7])+ny*(f*q[a+8]+u*q[b+8]+v*q[c+8]);
            const sky=.66+.134*(f*q[a+9]+u*q[b+9]+v*q[c+9]);
            const key=Math.max(0,dl)*.53;
            const spec=highlights[(rm>>5)*256+Math.min(255,Math.max(0,Math.round(nh*255)))];
            const beam=spec*(.16+key);
            const reflected=beam*metal+.64*emission;
            const white=beam*(78-30*metal);
            const light=1-.09*metal;
            depth[pixel]=z; owners[pixel]=index;
            pixels[dst]=(rgb>>11)*8.226*tr*((sky-.036+key)*light+reflected)+white;
            pixels[dst+1]=((rgb>>5)&63)*4.048*tg*((sky+.013+.89*key)*light+reflected)+white;
            pixels[dst+2]=(rgb&31)*8.226*tb*((sky+.076+.72*key)*light+reflected)+white;
            pixels[dst+3]=255;
          }
        }
      }
      start=limit;
    }
  }
  return {place,draw};
}

if (typeof module!=="undefined") module.exports=studioBodyPreview;

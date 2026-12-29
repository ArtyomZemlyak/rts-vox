/* A bounded orthographic workbench. Repaint on input only. Box visibility and
 * click picking use the same depth buffer. No WebGL context or external asset. */
"use strict";
function studioViewport(layout,data) {
  const palette=data.palette;
  const textures = {};
  function bytes(src) {
    if(typeof Uint8Array.fromBase64==="function") return Uint8Array.fromBase64(src);
    const raw=atob(src), result=new Uint8Array(raw.length);
    for(let i=0;i<raw.length;i++) result[i]=raw.charCodeAt(i);
    return result;
  }
  for(const [id,tex] of Object.entries(data.surfaces||{})) {
    const item=textures[id]={side:tex.side,rgba:bytes(tex.rgba)};
    const detail=tex.detail;
    if(!detail?.maps?.length) continue;
    // XY, occlusion, perceptual roughness, metalness, sRGB. The top RGB
    // is already present in the legacy RGBA used by other materials.
    item.finish=detail.finish;
    item.mips=detail.maps.map((encoded,k)=>{
      const side=tex.side>>k, raw=bytes(encoded);
      if(raw.length!==side*side*(k?8:5)) throw Error("WPK3: "+id);
      if(k) return {side,texels:raw};
      const texels=new Uint8Array(8*side*side);
      for(let i=0;i<side*side;i++) {
        for(let c=0;c<5;c++) texels[i*8+c]=raw[i*5+c];
        for(let c=0;c<3;c++) texels[i*8+5+c]=item.rgba[i*4+c];
      }
      return {side,texels};
    });
  }
  const forms=data.geometry||{};
  const bodies=data.bodies ? studioBodyPreview(data.bodies) : null;
  function instance(objects,index,key,base,scale,yaw,tint,atlas,frames) {
    const s=scale, mesh=forms[key], twoSided=atlas==="pine";
    const tex=textures[atlas], finish=frames && tex?.finish?.[key];
    // Three inverse-transposed normals and tints plus one shared UV tangent.
    // Flat shading remains available in plan and for old colour-only bundles.
    const token=finish && key+":"+yaw+":"+s;
    const cached=finish && frames.get(token);
    const frame=cached || (finish ? new Float32Array(mesh.length*8) : null);
    if(frame && !cached) frames.set(token,frame);
    for(let i=0;i<mesh.length;i+=3) {
      const rgb=[0,0,0], normal=[0,0,0], points=[], uv=[];
      for(let j=0;j<3;j++) {
        let [x,y,z,nx,ny,nz,u,v,c]=mesh[i+j];
        for(let turn=0;turn<yaw;turn++) {
          [x,z]=[1-z,x];[nx,nz]=[-nz,nx];
        }
        points.push([base[0]+x*s[0],base[1]+y*s[1],base[2]+z*s[2]]);
        normal[0]+=nx/s[0];normal[1]+=ny/s[1];normal[2]+=nz/s[2];
        rgb[0]+=(c>>16)&255;rgb[1]+=(c>>8)&255;rgb[2]+=c&255;
        if(frame && !cached) {
          const q=i*8+j*6;
          nx/=s[0];ny/=s[1];nz/=s[2];
          const r=1/Math.sqrt(nx*nx+ny*ny+nz*nz);
          frame[q]=nx*r;frame[q+1]=ny*r;frame[q+2]=nz*r;
          frame[q+3]=((c>>16)&255)/255;frame[q+4]=((c>>8)&255)/255;frame[q+5]=(c&255)/255;
        }
        uv.push(u,v);
      }
      const m=Math.hypot(...normal)||1;
      const [x,y,z]=normal.map(c=>c/m);
      const light=Math.max(0,(-.79*x+y+.51*z)*.73);
      const sky=.42+.29*(y*.5+.5);
      const shade=[sky+light*.75,sky+.05+light*.63,sky+.13+light*.46];
      const color=rgb.map((c,n)=>c/3*(tex?1.18:tint[n]/255));
      const texture=tex&&{tex,uv,cutout:twoSided,granite:atlas==="stone"};
      if(frame && !cached) {
        const q=i*8+18,dv=uv[3]-uv[1],dw=uv[5]-uv[1];
        const det=(uv[2]-uv[0])*dw-(uv[4]-uv[0])*dv;
        // world_props/pack.rs compute_tangents, expressed in placed space.
        // WKM3 validates front-facing normals, so sign(det) gives handedness.
        let len=0;
        for(let k=0;k<3;k++) {
          const raw=(points[1][k]-points[0][k])*dw-(points[2][k]-points[0][k])*dv;
          frame[q+k]=raw;len+=raw*raw;
        }
        if(len>1e-18 && Math.abs(det)>1e-10) {
          const inv=Math.sign(det)/Math.sqrt(len);
          for(let k=0;k<3;k++) frame[q+k]*=inv;
          frame[q+3]=det;
        }
      }
      if(frame && frame[i*8+21]) {
        texture.frame=frame;texture.offset=i*8;texture.finish=finish;
      }
      objects.push({index,points,shade,color,texture});
    }
  }
  const paint = Object.fromEntries(Object.entries(palette).map(([id,c]) =>
    [id, [1,3,5].map(i => parseInt(c.slice(i,i+2),16))]));
  const surface = (w,h) => {
    const el = document.createElement("canvas");
    el.width=w; el.height=h;
    return el;
  };
  const tau = Math.PI * 2;
  const unit = (v,m) => [v[0]*m,v[1]*m,v[2]*m];
  const add = (a,b) => [a[0]+b[0],a[1]+b[1],a[2]+b[2]];
  function basis(o, x, y, z) {
    const project = (u,v,w) => add(o,add(unit(x,u),add(unit(y,v),unit(z,w))));
    // The projection is orthogonal up to scale. Points on a plane at y
    // are invertible even when the highest visible fragment is behind it.
    function plane(i,j,h=0) {
      const det = x[0]*z[1] - x[1]*z[0];
      const a=i-o[0]-h*y[0], b=j-o[1]-h*y[1];
      return [(a*z[1]-b*z[0])/det,(b*x[0]-a*x[1])/det];
    }
    return {o,x,y,z,project,plane};
  }
  function camera(w,h,view) {
    const c=Math.cos(view.az), s=Math.sin(view.az);
    const a=Math.cos(view.el), b=Math.sin(view.el);
    const k=Math.min(w,h)*view.zoom/512;
    const x=[k*c,k*s*b,s*a], y=[0,-a*k,b], z=[-k*s,k*c*b,c*a];
    const p=basis([0,0,0],x,y,z).project(...view.focus);
    return {...basis([w*.5-p[0],h*.5-p[1],-p[2]],x,y,z),k};
  }
  function geometry(list,map,visuals) {
    let xl=Infinity,xh=-Infinity,zl=Infinity,zh=-Infinity,top=0;
    const objects = [],frames=new Map();
    const floor = map ? Math.min(...map.flat().map(t=>t[0]))-3 : 80;
    if(map) {
      xl=zl=0; xh=zh=layout.side;
      for(const [j,row] of map.entries()) for(const [i,[level,mat]] of row.entries()) {
        const h=level-floor,k=layout.cell;
        const color=[1,3,5].map(n=>parseInt(layout.surfaces[mat][1].slice(n,n+2),16)*.73);
        objects.push({x:i*k,y:0,z:j*k,w:k,h,d:k,color,index:-2});
        top=Math.max(top,h);
      }
    }
    for (const [index, p] of list.entries()) {
      const [a,b] = p.at, model=layout.model(p), [u,y,v]=model.size;
      const offset=layout.ground(map,a,b)-floor;
      xl=Math.min(a,xl); xh=Math.max(a+u,xh);
      zl=Math.min(b,zl); zh=Math.max(b+v,zh); top=Math.max(y+offset,top);
      if(visuals && bodies && bodies.place(objects,p,index,[a,offset,b],model.size)) continue;
      if(visuals && p.id==="pine" && forms.pine && forms.pine_trunk) {
        const root=[a+u/2,offset,b+v/2], scale=[u,y,v];
        const profile=data.conifers?.[p.variant];
        const detail=list.length<=2;
        const wood=detail && forms[profile+"_limbs"] ? profile+"_limbs" : "pine_trunk";
        const leaf=profile+(detail?"":"_mid");
        instance(objects,index,wood,root,scale,0,paint.wood,"bark");
        instance(objects,index,forms[leaf]?leaf:"pine",root,scale,0,paint.foliage,"pine");
        continue;
      }
      for (const [x,y,z,X,Y,Z,m,key] of model.boxes) {
        const profile=/^(crag|shore|arc|fab)_/.test(key)&&key.slice(0,-1)+"0";
        if(visuals && profile && forms[profile]) {
          // WKM3 colour is already authored per vertex. Physical glass
          // can be a lamp lens (passive) or an actual interior window.
          const built=/^(arc|fab)_/.test(key);
          const surface=key.startsWith("arc_g_") ? "windows"
            : /^fab_(body|cheek|winch)_/.test(key) ? "sand"
            : ({rock:"stone",wood:"bark",steel:"metal",concrete:"concrete",
                sand:"sand",glass:"metal",ore:"stone"})[m];
          instance(objects,index,profile,[x+a,y+offset,z+b],[X-x,Y-y,Z-z],
            (Number(key.at(-1))+p.yaw)%4,built?[255,255,255]:paint[m],surface,frames);
        } else objects.push({x:x+a,y:y+offset,z:z+b,w:X-x,h:Y-y,d:Z-z,color:paint[m],index});
      }
    }
    const extent=list.length||map ? [xl,xh,zl,zh,top] : [layout.lo,layout.hi,layout.lo,layout.hi,0];
    return {objects,extent,floor};
  }
  function fitView(extent,w,h,plan=false,thumb=false) {
    const [a,b,c,d,y]=extent;
    const focus=[(a+b)/2,plan ? 0 : y*.44,(c+d)/2];
    const view={focus,az:plan?0:.61,el:plan?Math.PI/2:thumb?.56:.66,zoom:1};
    const cam=camera(w,h,view);
    let dx=1,dy=1;
    for(const x of [a,b]) for(const z of [c,d]) for(const t of [0,y]) {
      const p=cam.project(x,t,z);
      dx=Math.max(dx,Math.abs(p[0]-w/2));
      dy=Math.max(dy,Math.abs(p[1]-h/2));
    }
    view.zoom=Math.min(w/(2*dx),h/(2*dy))*(thumb?.79:.83);
    return view;
  }

  // The oblique shadow map uses x+drift.x*y, z+drift.y*y. Point the
  // material light back along that exact ray, independently of the camera.
  const drift=[.79,-.51];
  const sunInv=1/Math.hypot(...drift,1);
  const lx=-drift[0]*sunInv,ly=sunInv,lz=-drift[1]*sunInv;
  function halfVector(cam) {
    const x=lx+cam.x[2],y=ly+cam.y[2],z=lz+cam.z[2];
    const r=1/Math.hypot(x,y,z);
    return [x*r,y*r,z*r];
  }
  // Choose a supplied WPK mip by projected texel area. Bilinear repeat
  // stays continuous across negative coordinates and UV tile boundaries.
  const sample=new Float32Array(8);
  function relief(pixels,dst,texture,mip,half,x,y,a,b) {
    const {side,texels}=mip,mask=side-1;
    x=x*side-.5;y=y*side-.5;
    const i=Math.floor(x),j=Math.floor(y),fx=x-i,fy=y-j;
    const u=8*(i&mask),v=8*((i+1)&mask),m=8*side*(j&mask),n=8*side*((j+1)&mask);
    const w0=(1-fx)*(1-fy),w1=fx*(1-fy),w2=(1-fx)*fy,w3=fx*fy;
    for(let c=0;c<8;c++) sample[c]=w0*texels[m+u+c]+w1*texels[m+v+c]
        +w2*texels[n+u+c]+w3*texels[n+v+c];
    const f=texture.frame,q=texture.offset,g=1-a-b;
    let nx=g*f[q]+a*f[q+6]+b*f[q+12], ny=g*f[q+1]+a*f[q+7]+b*f[q+13];
    let nz=g*f[q+2]+a*f[q+8]+b*f[q+14];
    const inv=1/Math.sqrt(Math.max(1e-8,nx*nx+ny*ny+nz*nz));
    nx*=inv;ny*=inv;nz*=inv;
    const tx=f[q+18],ty=f[q+19],tz=f[q+20],proj=tx*nx+ty*ny+tz*nz;
    // Orthogonalize dP/du at the interpolated normal. BC5 is OpenGL +Y.
    const norm=1/Math.sqrt(Math.max(1e-6,1-proj*proj));
    const dx=sample[0]/127.5-1,dy=sample[1]/127.5-1;
    const tu=dx*norm,tv=(f[q+21]<0?-dy:dy)*norm;
    const tn=Math.sqrt(Math.max(0,1-dx*dx-dy*dy))-tu*proj;
    const X=tn*nx+tu*tx+tv*(ny*tz-nz*ty);
    const Y=tn*ny+tu*ty+tv*(nz*tx-nx*tz);
    const Z=tn*nz+tu*tz+tv*(nx*ty-ny*tx);
    const key=Math.max(0,lx*X+ly*Y+lz*Z);
    const nh=Math.min(1,Math.max(0,X*half[0]+Y*half[1]+Z*half[2]));
    const rough=Math.max(.14,texture.finish[0]*sample[3]/255);
    const metal=texture.finish[1]*sample[4]/255;
    // A bounded GGX lobe in the workbench's display-space lighting model.
    // AO attenuates sky only. Depth shadow, rim and selection follow as usual.
    const r2=rough*rough,alpha2=r2*r2,d=1+(alpha2-1)*nh*nh;
    const beam=key*alpha2/(alpha2+5*d*d);
    const sky=(.594+.16*ny)*(.39+.61*sample[2]/255);
    const diffuse=1-.19*metal, white=beam*48*(1-metal), reflection=beam*.74*metal;
    if(texture.granite) {
      // Same cool granite grade as the colour-only branch below, before
      // owner tint, AO or specular. Keep headroom for the additive lobe.
      const l=.2126*sample[5]+.7152*sample[6]+.0722*sample[7];
      sample[5]=1.15*(.14*sample[5]+.84*l);
      sample[6]=1.15*(.14*sample[6]+.86*l);
      sample[7]=1.15*(.14*sample[7]+.96*l);
    }
    const red=sample[5]*(g*f[q+3]+a*f[q+9]+b*f[q+15]);
    const green=sample[6]*(g*f[q+4]+a*f[q+10]+b*f[q+16]);
    const blue=sample[7]*(g*f[q+5]+a*f[q+11]+b*f[q+17]);
    pixels[dst]=red*((sky+.72*key)*diffuse+reflection)+white;
    pixels[dst+1]=green*((sky*1.068+.61*key)*diffuse+reflection)+white*.97;
    pixels[dst+2]=blue*((sky*1.17+.48*key)*diffuse+reflection)+white*.89;
    pixels[dst+3]=255;
  }

  // Rasterize parallelograms directly at pixel centres. Using the same rule
  // on every edge keeps adjacent boxes closed in both projections.
  function face(buf,p,u,v,shade,color,index,triangle=false,texture=null,half=null) {
    const det=u[0]*v[1]-v[0]*u[1];
    if(Math.abs(det)<.00001) return;
    const {w,h,depth,pixels,owners}=buf;
    const x0=Math.max(0,Math.floor(p[0]+Math.min(0,u[0])+Math.min(0,v[0])));
    const x1=Math.min(w,Math.ceil(p[0]+Math.max(0,u[0])+Math.max(0,v[0])));
    const y0=Math.max(0,Math.floor(p[1]+Math.min(0,u[1])+Math.min(0,v[1])));
    const y1=Math.min(h,Math.ceil(p[1]+Math.max(0,u[1])+Math.max(0,v[1])));
    if(x0>=x1 || y0>=y1) return;
    const da=v[1]/det, db=-u[1]/det;
    let mip=null;
    if(half && texture?.frame) {
      const {tex,frame,offset}=texture;
      const area=Math.abs(frame[offset+21]/det)*tex.side*tex.side;
      const k=Math.max(0,Math.min(tex.mips.length-1,Math.round(.5*Math.log2(area))));
      mip=tex.mips[k];
    }
    for(let j=y0;j<y1;j++) {
      let a=(x0+.5-p[0])*da-(j+.5-p[1])*v[0]/det;
      let b=(x0+.5-p[0])*db+(j+.5-p[1])*u[0]/det;
      for(let i=x0,id=j*w+i; i<x1; i++,id++,a+=da,b+=db) {
        if(a<0 || a>=1 || b<0 || b>=1 || (triangle && a+b>1)) continue;
        const z=p[2]+a*u[2]+b*v[2];
        if(z<=depth[id]) continue;
        // Opaque surfaces never need a material lookup for the shadow map.
        if(!pixels && !texture?.cutout) {depth[id]=z;continue;}
        let r=1,g=1,blue=1;
        if(texture) {
          const {tex,uv,cutout}=texture, side=tex.side;
          const x=uv[0]*(1-a-b)+uv[2]*a+uv[4]*b;
          const y=uv[1]*(1-a-b)+uv[3]*a+uv[5]*b;
          if(mip) {
            depth[id]=z;
            owners[id]=index;
            relief(pixels,4*id,texture,mip,half,x,y,a,b);
            continue;
          }
          const t=4*(Math.floor((y-Math.floor(y))*side)*side+Math.floor((x-Math.floor(x))*side));
          if(cutout && tex.rgba[t+3]<108) continue;
          r=tex.rgba[t]/255;g=tex.rgba[t+1]/255;blue=tex.rgba[t+2]/255;
          // Preserve mineral detail while grading the small sRGB preview
          // toward neutral granite under the cool diffuse sky.
          if(texture.granite) {
            const y=.2126*r+.7152*g+.0722*blue;
            r=.14*r+.84*y; g=.14*g+.86*y; blue=.14*blue+.96*y;
          }
        }
        depth[id]=z;
        if(!pixels) continue;
        owners[id]=index;
        const k=4*id;
        pixels[k]=color[0]*shade[0]*r; pixels[k+1]=color[1]*shade[1]*g;
        pixels[k+2]=color[2]*shade[2]*blue; pixels[k+3]=255;
      }
    }
  }
  const upper=[1.27,1.23,1.13], east=[.54,.65,.78], west=[1.07,1.03,.94];
  const near=[.9,.93,.98], far=[.46,.54,.66];
  function drawBoxes(buf,cam,objects,sun=false) {
    const half=!sun && cam.y[2]!==1 ? halfVector(cam) : null;
    const X=sun?false:cam.x[2]>0, Z=sun?true:cam.z[2]>0;
    for(const object of objects) {
      if(object.body) {
        bodies.draw(buf,cam,object,sun);
        continue;
      }
      const {x,y,z,w,h,d,color,index,points,texture,shade}=object;
      if(points) {
        const [a,b,c]=points.map(q=>cam.project(...q));
        const u=b.map((x,i)=>x-a[i]), v=c.map((x,i)=>x-a[i]);
        face(buf,a,u,v,shade,color,index,true,texture,half);
        continue;
      }
      const p=cam.project(x,y,z), u=unit(cam.x,w), v=unit(cam.y,h), l=unit(cam.z,d);
      face(buf,add(p,v),u,l,upper,color,index);
      face(buf,X?add(p,u):p,l,v,X?east:west,color,index);
      face(buf,Z?add(p,l):p,u,v,Z?near:far,color,index);
    }
    if(!sun && bodies) {
      for(const object of objects) if(object.veil) bodies.draw(buf,cam,object,false,true);
    }
  }
  // An oblique depth map in ground coordinates doubles as the contact shadow.
  // Its cost does not depend on the zoom level of the workbench.
  let earth=null;
  function lighting(extent,objects,thumb,mesh=null) {
    const [x,X,z,Z,height]=extent;
    const len=Math.max(X-x,Z-z)+height+14;
    const k=(thumb?176:768)/len, w=thumb?176:768;
    const left=x-7, back=z-height-7;
    const sun=basis([-left*k,-back*k,0],[k,0,0],[k*drift[0],k*drift[1],1],[0,k,0]);
    const depth=new Float32Array(w*w);
    if(mesh) earth.draw({depth,w,h:w},sun,mesh);
    drawBoxes({depth,w,h:w},sun,objects,true);
    const floor=surface(w,w), ctx=floor.getContext("2d");
    const img=ctx.createImageData(w,w), rgba=img.data;
    for(let n=0;n<depth.length;n++) if(depth[n]>.01) {
      rgba[4*n]=3; rgba[4*n+1]=11; rgba[4*n+2]=20;
      rgba[4*n+3]=Math.round(124-38*depth[n]/height);
    }
    ctx.putImageData(img,0,0);
    return {k,w,left,back,depth,floor};
  }
  function bake(list,thumb=false,map=null,visuals=true) {
    const {extent,objects,floor:base}=geometry(list,map,visuals);
    let raw=null,sculpted=null;
    // Physical columns remain authoritative in Plan, Terrain and Physics.
    // Only prepare the skin when an oblique visual frame is actually needed.
    function oblique() {
      if(sculpted) return sculpted;
      if(!earth) {
        const factory=typeof studioEarth==="function"?studioEarth:require("./earth.js");
        earth=factory(layout,textures);
      }
      const mesh=earth.bake(map,list,base);
      const models=objects.slice(map.length*map.length);
      sculpted={mesh,objects:models,light:lighting(extent,models,false,mesh)};
      return sculpted;
    }
    // Highest valid intersection wins for this elevated orthographic camera.
    const levels=map?[...new Set(map.flat().map(t=>t[0]))].sort((a,b)=>b-a):[];
    return {extent,objects,list,base,map,levels,
      oblique:visuals && map && !thumb ? oblique:null,
      get light() {return raw || (raw=lighting(extent,objects,thumb));}
    };
  }
  function terrainPoint(scene,cam,i,j) {
    for(const h of scene.levels) {
      const [x,z]=cam.plane(i,j,h-scene.base);
      if(x>=0 && z>=0 && x<layout.side && z<layout.side && layout.ground(scene.map,x,z)===h)
        return [x,z];
    }
    return cam.plane(i,j);
  }

  function line(ctx,a,b) {
    ctx.moveTo(a[0],a[1]); ctx.lineTo(b[0],b[1]);
  }
  function outline(ctx,cam,x,z,w,d,level=0) {
    const a=cam.project(x,level,z), b=cam.project(x+w,level,z);
    const c=cam.project(x+w,level,z+d), e=cam.project(x,level,z+d);
    ctx.beginPath(); line(ctx,a,b); ctx.lineTo(c[0],c[1]); ctx.lineTo(e[0],e[1]); ctx.closePath();
  }
  function table(ctx,cam,w,h,step) {
    const {lo,hi}=layout;
    outline(ctx,cam,lo,lo,hi-lo,hi-lo);
    ctx.fillStyle="rgba(128,163,177,.065)";ctx.fill();
    for(const spacing of [step,50]) {
      if(spacing*cam.k<7 && spacing!==50) continue;
      ctx.beginPath();
      for(let x=Math.ceil(lo/spacing)*spacing;x<=hi;x+=spacing) {
        line(ctx,cam.project(x,0,lo),cam.project(x,0,hi));
        line(ctx,cam.project(lo,0,x),cam.project(hi,0,x));
      }
      ctx.lineWidth=1;ctx.strokeStyle=spacing===50?"#96bdcb37":"#96bdcb1c";ctx.stroke();
    }
    outline(ctx,cam,lo,lo,hi-lo,hi-lo);
    ctx.strokeStyle="#a6d0dd77";ctx.lineWidth=1.5;ctx.stroke();
  }
  function shadow(ctx,cam,light) {
    const {k,left,back,floor}=light, p=cam.project(left,0,back);
    ctx.save();
    ctx.transform(cam.x[0]/k,cam.x[1]/k,cam.z[0]/k,cam.z[1]/k,p[0],p[1]);
    ctx.imageSmoothingEnabled=true;
    ctx.drawImage(floor,0,0);
    ctx.restore();
  }
  function fragment(buf,cam,light,active,sculpted=false) {
    const {w,h,pixels,depth,owners}=buf, {x,y,z,o,k}=cam;
    const sun=light.depth, L=light.w, scale=light.k;
    const edge=1.5/k, bias=Math.max(1.05/scale,1/k), grab=active>=0;
    for(let j=0, n=0;j<h;j++) for(let i=0;i<w;i++,n++) {
      if(owners[n]===-1) continue;
      const d=depth[n]-o[2], sx=(i+.5-o[0])/(k*k), sy=(j+.5-o[1])/(k*k);
      const height=sy*y[1]+d*y[2];
      const u=Math.floor((sx*x[0]+sy*x[1]+d*x[2]+height*drift[0]-light.left)*scale);
      const v=Math.floor((sx*z[0]+sy*z[1]+d*z[2]+height*drift[1]-light.back)*scale);
      const f=u+v*L, receiver=height+bias;
      const soil=sculpted && owners[n]===-2;
      let shade=((sun[f]>receiver)*2+(sun[f-1]>receiver)+(sun[f+1]>receiver)
        +(sun[f-L]>receiver)+(sun[f+L]>receiver))/6;
      if(soil && u>1 && v>1 && u+2<L && v+2<L) {
        // Wider penumbra on the diffuse ground receiver only.
        const far=receiver+1.1/scale;
        shade=.6*shade+.05*((sun[f+2]>far)+(sun[f-2]>far)
          +(sun[f+2*L]>far)+(sun[f-2*L]>far)
          +(sun[f+L+1]>far)+(sun[f+L-1]>far)
          +(sun[f-L+1]>far)+(sun[f-L-1]>far));
      }
      const px=4*n;
      let occ=0, rim=0;
      if(i>0 && j>0 && i<w-1 && j<h-1) {
        occ=(depth[n-1]-depth[n]>edge)+(depth[n+1]-depth[n]>edge)
          +(depth[n-w]-depth[n]>edge)+(depth[n+w]-depth[n]>edge);
        if(soil) {
          // A continuously sloping face is not a box edge.
          occ=(owners[n-1]>=0)+(owners[n+1]>=0)+(owners[n-w]>=0)+(owners[n+w]>=0);
        } else rim=depth[n]-depth[n-w]>edge || depth[n]-depth[n-1]>edge ? 19:0;
      }
      const ao=1-.12*occ-.18*Math.max(0,1-height/3);
      pixels[px]=pixels[px]*ao*(1-.45*shade)+rim;
      pixels[px+1]=pixels[px+1]*ao*(1-.36*shade)+rim;
      pixels[px+2]=pixels[px+2]*ao*(1-.24*shade)+rim;
      if(grab && owners[n]===active && (owners[n-w]!==active || owners[n+w]!==active ||
          owners[n-1]!==active || owners[n+1]!==active)) {
        pixels[px]=112; pixels[px+1]=248; pixels[px+2]=213;
      }
    }
  }
  // Reuse the full viewport's staging surface during orbit and selection.
  // Thumbnails use small, short-lived buffers, independent of the main view.
  const reuse=new Map();
  function buffer(w,h,slot) {
    const old=reuse.get(slot);
    if(old && old.w===w && old.h===h) {
      old.pixels.fill(0);
      return old;
    }
    const top=surface(w,h),layer=top.getContext("2d"),img=layer.createImageData(w,h);
    const next={w,h,top,layer,img,pixels:img.data,depth:new Float32Array(w*h),owners:new Int16Array(w*h)};
    reuse.set(slot,next);
    return next;
  }
  function render(canvas,scene,view,{active=-1,grid=10,thumb=false}={}) {
    const w=canvas.width,h=canvas.height;
    const ctx=canvas.getContext("2d"),cam=camera(w,h,view);
    ctx.clearRect(0,0,w,h);
    if(!thumb && grid && !scene.map) table(ctx,cam,w,h,grid);
    const layer3d=scene.oblique && view.el!==Math.PI/2 && !thumb ? scene.oblique():scene;
    shadow(ctx,cam,layer3d.light);
    const buf=buffer(w,h,thumb?"thumbnail":"viewport");
    const {top,layer,img,depth,owners}=buf;
    depth.fill(-Infinity);owners.fill(-1);
    if(layer3d.mesh) earth.draw(buf,cam,layer3d.mesh);
    drawBoxes(buf,cam,layer3d.objects);
    fragment(buf,cam,layer3d.light,active,!!layer3d.mesh);
    layer.putImageData(img,0,0); ctx.drawImage(top,0,0);
    if(!thumb && scene.map && grid && view.el===Math.PI/2) {
      ctx.beginPath();
      for(let i=0;i<=layout.side;i+=layout.cell) {
        line(ctx,cam.project(i,0,0),cam.project(i,0,layout.side));
        line(ctx,cam.project(0,0,i),cam.project(layout.side,0,i));
      }
      ctx.strokeStyle="#c7e7df4b";ctx.lineWidth=1;ctx.stroke();
      outline(ctx,cam,layout.lo,layout.lo,layout.hi-layout.lo,layout.hi-layout.lo);
      ctx.strokeStyle="#cee6e2ad";ctx.lineWidth=2;ctx.stroke();
    }
    if(!thumb && view.el===Math.PI/2 && layout.reserved.length) {
      ctx.fillStyle="#efb57323";ctx.strokeStyle="#efb573b0";ctx.lineWidth=1.5;
      for(const [x,z,X,Z] of layout.reserved) {
        outline(ctx,cam,x,z,X-x,Z-z);
        ctx.fill();ctx.stroke();
      }
    }
    return {cam, owners, w, h};
  }
  function thumbnail(canvas,p,visuals=true) {
    const scene=bake([{...p,at:[0,0]}],true,null,visuals);
    const view=fitView(scene.extent,canvas.width,canvas.height,false,true);
    render(canvas,scene,view,{thumb:true});
    // The inspector describes this exact draw, including missing variants.
    if(!visuals) return "physics";
    if(scene.objects[0]?.body) return "body";
    if(!scene.objects.some(o=>o.points)) return "blocks";
    return scene.objects.every(o=>o.points) ? "surface" : "mixed";
  }
  return {bake, fitView, render, outline, thumbnail, terrainPoint, tau};
}

if(typeof module!=="undefined") module.exports=studioViewport;

function shapeGrid(p){
  if(!p.cuts)return null;
  const codes=new Uint8Array(p.size.reduce((a,b)=>a*b));
  for(let i=0;i<p.cuts.length;i+=6)codes[parseInt(p.cuts.slice(i,i+5),16)]=Number(p.cuts[i+5]);
  return codes;
}
function height(code,x,z){
  switch(code){
    case 1:return .5;
    case 2:return x;
    case 3:return 1-x;
    case 4:return z;
    case 5:return 1-z;
    default:return 1;
  }
}
// Match the game's plane equations. Only a higher cell emits the wall
// between adjacent shapes. Opposing slopes meet exactly at their crossing.
function cutFace(verts,off,axis,side,code,adjacent){
  const u=(axis+1)%3,v=(axis+2)%3;
  const coord=[0,0,0];coord[axis]=1-side;
  const bottom=[0,0],top=[0,0];
  if(axis!==1){
    for(let i=0;i<2;i++){
      coord[2-axis]=i;
      coord[axis]=1-side;
      top[i]=height(code,coord[0],coord[2]);
      coord[axis]=side;
      if(adjacent)bottom[i]=height(adjacent,coord[0],coord[2]);
    }
    coord[axis]=1-side;
  }
  for(let j=0;j<4;j++){
    coord[u]=j&1;coord[v]=j>>1;
    const k=off+j*3;
    if(axis===1){
      if(!side)verts[k+1]=height(code,coord[0],coord[2])-1;
    }else{
      const a=2-axis,t=coord[a];
      if(top[t]<bottom[t]&&top[1-t]>bottom[1-t]){
        const d=top[0]-bottom[0],cross=d/(d-top[1]+bottom[1]);
        verts[k+a]=cross-t;
        verts[k+1]=top[0]+cross*(top[1]-top[0])-coord[1];
      }else{
        verts[k+1]=(coord[1]?Math.max(top[t],bottom[t]):bottom[t])-coord[1];
      }
    }
  }
}
// Sparse displacements come from the game renderer's shared-corner mesh.
// The key distinguishes even coincident corners on a rotating layer boundary.
const address=(x,y,z,upper)=>x+(y<<8)+(z<<16)+(upper<<24);
function displacements(p){
  const map=new Map();
  if(!p.geometry||p.cuts)return map;
  const data=bytes(bundles[p.geometry].facets);
  const delta=new Int8Array(data.buffer);
  for(let i=0;i<data.length;i+=7){
    const id=address(data[i+1],data[i+2],data[i+3],data[i]);
    map.set(id,[delta[i+4]/256,delta[i+5]/256,delta[i+6]/256]);
  }
  return map;
}
function fitFaces(p,lists,occupied){
  if(!p.offsets.size&&!p.shapes)return null;
  const stride=[1,256,65536];
  return lists.map((list,s)=>{
    const axis=s>>1,du=stride[(axis+1)%3],dv=stride[(axis+2)%3];
    const vertices=new Float32Array(list.length*2);
    const changed=new Uint8Array(list.length/6);
    for(let i=0;i<list.length;i+=6){
      if(p.shapes){
        const [w,h]=p.size,x=list[i],y=list[i+1],z=list[i+2];
        const pos=x+w*(y+h*z),other=[x,y,z][axis]+(s&1?-1:1);
        const n=pos+[1,w,w*h][axis]*(s&1?-1:1);
        const adjacent=other>=0&&other<p.size[axis]&&occupied[n]?p.shapes[n]:0;
        if(p.shapes[pos]||adjacent){
          cutFace(vertices,i*2,axis,s&1,p.shapes[pos],adjacent);
          changed[i/6]=1;
        }
        continue;
      }
      const base=address(list[i],list[i+1],list[i+2],list[i+1]>=p.split)+((s&1)?0:stride[axis]);
      for(let j=0;j<4;j++){
        const d=p.offsets.get(base+du*(j&1)+dv*(j>>1));
        if(d){
          vertices.set(d,i*2+j*3);changed[i/6]=1;
        }
      }
    }
    return {vertices,changed,clipped:!!p.shapes};
  });
}
function triangle(canvas,pts,a,b,c,sgn,tile,baseTone){
  const x=pts[a],y=pts[a+1],z=pts[a+2];
  const ax=pts[b]-x,ay=pts[b+1]-y,az=pts[b+2]-z;
  const bx=pts[c]-x,by=pts[c+1]-y,bz=pts[c+2]-z;
  const det=ax*by-ay*bx;
  if(det*sgn>=-1e-6)return;
  const w=canvas.width,h=canvas.height;
  const xmin=Math.max(0,Math.ceil(x+Math.min(0,ax,bx)-.00001));
  const xmax=Math.min(w-1,Math.floor(x+Math.max(0,ax,bx)+.00001));
  const ymin=Math.max(0,Math.ceil(y+Math.min(0,ay,by)-.00001));
  const ymax=Math.min(h-1,Math.floor(y+Math.max(0,ay,by)+.00001));
  const du=pts[b+3]-pts[a+3],dv=pts[b+4]-pts[a+4];
  const eu=pts[c+3]-pts[a+3],ev=pts[c+4]-pts[a+4];
  const {depth,out}=canvas;
  for(let row=ymin;row<=ymax;row++){
    const t=row-y;
    for(let col=xmin,pos=row*w+xmin;col<=xmax;col++,pos++){
      const s=col-x,l=(s*by-t*bx)/det,r=(t*ax-s*ay)/det;
      if(l<-.00001||r<-.00001||l+r>1.00001)continue;
      const d=z+az*l+bz*r;
      if(d<=depth[pos])continue;
      const u=pts[a+3]+du*l+eu*r,v=pts[a+4]+dv*l+ev*r;
      depth[pos]=d;
      out[pos]=LUT[256*((tile>>>((u>=.5?4:0)+(v>=.5?8:0)))&15)+baseTone];
    }
  }
}
function skew(canvas,fit,i,pts,sx,sy,sz,a,scale,k,sgn,tile,ao,cam){
  const u=a[(k+1)%3],v=a[(k+2)%3];
  for(let j=0;j<4;j++){
    const p=j*5,t=2*i+3*j,x=fit.vertices[t],y=fit.vertices[t+1],z=fit.vertices[t+2];
    const du=j&1,dv=j>>1;
    pts[p]=sx+scale*(du*u[0]+dv*v[0]+x*a[0][0]+y*a[1][0]+z*a[2][0]);
    pts[p+1]=sy+scale*(du*u[1]+dv*v[1]+x*a[0][1]+y*a[1][1]+z*a[2][1]);
    pts[p+2]=sz+du*u[2]+dv*v[2]+x*a[0][2]+y*a[1][2]+z*a[2][2];
    // Explicit side planes clip the original painted lattice. Preserve
    // local UVs so hidden quadrants do not stretch over the remaining face.
    const clipped=fit.clipped && k!==1;
    pts[p+3]=du+(clipped?(k===0?y:x):0);
    pts[p+4]=dv+(clipped?(k===0?z:y):0);
  }
  // Opposite diagonals give one flat lighting normal per fitted quad.
  const ax=(pts[15]-pts[0])/scale,ay=(pts[16]-pts[1])/scale,az=pts[17]-pts[2];
  const bx=(pts[10]-pts[5])/scale,by=(pts[11]-pts[6])/scale,bz=pts[12]-pts[7];
  const x=ay*bz-az*by,y=az*bx-ax*bz,z=ax*by-ay*bx;
  const f=-sgn/(Math.sqrt(x*x+y*y+z*z)||1);
  const vertical=y*cam[1][1]+z*cam[2][1];
  const tone=clamp(ao*(.84+f*(.26*vertical-.21*x+.11*z))|0,0,255);
  if(ax*ax+ay*ay+az*az<=bx*bx+by*by+bz*bz){
    triangle(canvas,pts,0,5,15,sgn,tile,tone);
    triangle(canvas,pts,0,15,10,sgn,tile,tone);
  }else{
    triangle(canvas,pts,0,5,10,sgn,tile,tone);
    triangle(canvas,pts,5,15,10,sgn,tile,tone);
  }
}
// Orthographic CPU renderer. All face ownership stays in the source grid.
// No GPU, CDN, WASM or file fetch is needed, including on file:// URLs.
const hex=['000000','297ca8','363743','e0ebf5','1c2030','ffd54b','8e959f','20e3ad',
           'e3dabe','ff7622','ce6334','144e65','45dafe','c1ccd3','526477'];
const colours=hex.map(c=>[0,2,4].map(i=>parseInt(c.slice(i,i+2),16)));
const LUT=new Uint32Array(16*256);
for(let f=0;f<colours.length;f++) for(let i=0;i<256;i++){
  const t=i/180,em=f===7||f===12||f===5;
  const [r,g,b]=colours[f].map((c,k)=>Math.min(255,Math.round(c*(em ? .38+t*.75 : t)+[2,5,11][k]*Math.max(0,1.3-t))));
  LUT[f*256+i]=(255<<24)|(b<<16)|(g<<8)|r;
}
const bytes=s=>Uint8Array.from(atob(s),x=>x.charCodeAt(0));
const dot=(a,b)=>a[0]*b[0]+a[1]*b[1]+a[2]*b[2];
const clamp=(v,l,h)=>Math.max(l,Math.min(v,h));
function decode(key){
  const src=bundles[key],raw=bytes(src.cells);
  const parts=src.parts.map(p=>({...p, ink:new Map(),offsets:displacements(p),shapes:shapeGrid(p)}));
  // Runs in the packed stream can span multiple adjacent parts.
  let j=0,remaining=0,val=0;
  for(const p of parts){
    const len=p.size.reduce((a,b)=>a*b);
    p.data=new Uint8Array(len);
    for(let i=0;i<len;){
      if(!remaining){remaining=raw[j++];val=raw[j++]}
      if(!remaining||val===undefined||val>=colours.length)throw Error('Повреждён объём '+key);
      const run=Math.min(remaining,len-i);
      remaining-=run;
      if(val)p.data.fill(val,i,i+run);
      i+=run;
    }
  }
  if(remaining||j!==raw.length)throw Error('Неверная длина '+key);
  const paint=bytes(src.paint);
  for(let i=0;i<paint.length;i+=9){
    const p=parts[paint[i]],[w,h]=p.size;
    const id=paint[i+1]+w*(paint[i+2]+h*paint[i+3]);
    p.ink.set(6*id+paint[i+4],paint[i+5]|paint[i+6]<<4|paint[i+7]<<8|paint[i+8]<<12);
  }
  const lo=[Infinity,Infinity,Infinity],hi=[-Infinity,-Infinity,-Infinity];
  for(const p of parts){
    for(let a=0;a<3;a++){
      const side=p.axes.map(v=>v[a]);
      lo[a]=Math.min(lo[a],p.origin[a]+side.reduce((v,k,i)=>v+Math.min(0,k*p.size[i]),0));
      hi[a]=Math.max(hi[a],p.origin[a]+side.reduce((v,k,i)=>v+Math.max(0,k*p.size[i]),0));
    }
  }
  const center=lo.map((l,i)=>(l+hi[i])/2),extent=lo.map((l,i)=>Math.ceil(hi[i]-l-1e-5));
  return {key,parts,center,extent,lo,hi,count:src.count,mm:parts[0].mm,detail:paint.length/9};
}
// Build exposed faces once per slice. Angles, zoom and paint are independent.
function surfaces(model,axis=1,fraction=1,only=false){
  const stop=model.lo[axis]+model.extent[axis]*fraction;
  const limit=only||fraction<1;
  let visible=0;
  for(const p of model.parts){
    const [w,h,d]=p.size,wh=w*h;
    let a=p.data;
    if(limit){
      a=p.data.slice();
      const [kx,ky,kz]=p.axes.map(b=>b[axis]),base=p.origin[axis]+(kx+ky+kz)*.5;
      for(let z=0,i=0;z<d;z++)for(let y=0;y<h;y++){
        const s=base+ky*y+kz*z;
        for(let x=0;x<w;x++,i++){
          if(!a[i])continue;
          const v=s+kx*x;
          if(v>=stop||only&&v<stop-1)a[i]=0;
        }
      }
    }
    const lists=Array.from({length:6},()=>[]);
    const steps=[1,w,wh],q=[0,0,0];
    for(let z=0,i=0;z<d;z++)for(let y=0;y<h;y++)for(let x=0;x<w;x++,i++){
      const f=a[i];if(!f)continue;
      visible++;q[0]=x;q[1]=y;q[2]=z;
      for(let s=0;s<6;s++){
        const k=s>>1,neg=s&1;
        const j=i+(neg?-steps[k]:steps[k]);
        const inside=neg?q[k]>0:q[k]<p.size[k]-1;
        const seam=k===1&&(neg?y===p.split:y+1===p.split);
        if(inside&&a[j]&&!seam&&!(k!==1&&p.shapes?.[j]))continue;
        const cut=inside&&p.data[j]!==0;
        const u=(k+1)%3,v=(k+2)%3;
        let occ=0;
        if(inside&&!cut){
          for(let b=1;b<=2;b++){
            if(q[u]>=b&&a[j-b*steps[u]])occ++;
            if(q[u]+b<p.size[u]&&a[j+b*steps[u]])occ++;
            if(q[v]>=b&&a[j-b*steps[v]])occ++;
            if(q[v]+b<p.size[v]&&a[j+b*steps[v]])occ++;
          }
        }
        const ao=cut?192:181-10*occ+(((x*109+y*43+z*13)%11)-5);
        lists[s].push(x,y,z,f,p.ink.get(i*6+s)||f*4369,ao);
      }
    }
    p.faces=lists.map(l=>new Uint16Array(l));
    p.fitted=fitFaces(p,p.faces,a);
  }
  model.visible=visible;
}
function camera(yaw,pitch){
  const c=Math.cos(yaw),s=Math.sin(yaw),u=Math.sin(pitch),v=Math.cos(pitch);
  return [[c,0,-s],[s*u,-v,c*u],[s*v,u,c*v]];
}
function project(model,camera){
  const centre=model.center;
  return model.parts.map(p=>{
    const a=p.axes.map(v=>camera.map(b=>dot(b,v)));
    const o=camera.map(b=>dot(b,p.origin)-dot(b,centre));
    return {p,a,o};
  });
}
function frame(model,cam){
  let l=Infinity,r=-Infinity,t=Infinity,b=-Infinity;
  for(const {p,a,o} of project(model,cam)){
    for(let s=0;s<6;s++){
      const list=p.faces[s];
      for(let j=0;j<list.length;j+=6){
        const x=list[j]+.5,y=list[j+1]+.5,z=list[j+2]+.5;
        const u=o[0]+a[0][0]*x+a[1][0]*y+a[2][0]*z,v=o[1]+a[0][1]*x+a[1][1]*y+a[2][1]*z;
        if(u<l)l=u;if(u>r)r=u;if(v<t)t=v;if(v>b)b=v;
      }
    }
  }
  if(!Number.isFinite(l))return {w:1,h:1,x:0,y:0};
  return {w:r-l+1.6,h:b-t+1.6,x:(l+r)*.5,y:(t+b)*.5};
}
function render(canvas,model,{yaw,pitch,zoom=1,paint=true,slopes=true,highlight=false,fr,px=0,py=0}){
  const w=canvas.width,h=canvas.height;
  const cam=camera(yaw,pitch);
  const pts=new Float64Array(20);
  const bounds=fr||frame(model,cam);
  const scale=zoom*Math.min(w/bounds.w,h/bounds.h);
  const x0=w*(.5+px)-scale*bounds.x-.5,y0=h*(.5+py)-scale*bounds.y-.5;
  const ctx=canvas.getContext('2d');
  if(!canvas.buf||canvas.buf.width!==w||canvas.buf.height!==h){
    canvas.buf=ctx.createImageData(w,h);
    canvas.out=new Uint32Array(canvas.buf.data.buffer);
    canvas.depth=new Float32Array(w*h);
  }
  const out=canvas.out,depth=canvas.depth;
  depth.fill(-Infinity);out.fill(0);
  for(const {p,a,o} of project(model,cam)){
    const X=a[0][0]*scale,Y=a[1][0]*scale,Z=a[2][0]*scale;
    const A=a[0][1]*scale,B=a[1][1]*scale,C=a[2][1]*scale;
    const ox=x0+o[0]*scale,oy=y0+o[1]*scale;
    const dx=a[0][2],dy=a[1][2],dz=a[2][2];
    for(let s=0;s<6;s++){
      const k=s>>1,sgn=(s&1)?-1:1;
      const front=a[k][2]*sgn>=1e-6;
      const fit=slopes&&p.fitted?.[s];
      if(!front&&!fit)continue;
      const [ux,uy,uz]=a[(k+1)%3],[vx,vy,vz]=a[(k+2)%3];
      const det=(ux*vy-vx*uy)*scale;
      const iux=vy/det,iuy=-vx/det,ivx=-uy/det,ivy=ux/det;
      const cx=ox+((s&1)?0:a[k][0]*scale),cy=oy+((s&1)?0:a[k][1]*scale),cz=o[2]+((s&1)?0:a[k][2]);
      const xmin=scale*(Math.min(0,ux)+Math.min(0,vx)),xmax=scale*(Math.max(0,ux)+Math.max(0,vx));
      const ymin=scale*(Math.min(0,uy)+Math.min(0,vy)),ymax=scale*(Math.max(0,uy)+Math.max(0,vy));
      const normal=p.axes[k],len=Math.hypot(...normal);
      const vertical=sgn*normal[1]/len;
      const light=.84+.26*vertical-.21*a[k][0]*sgn/len+.11*a[k][2]*sgn/len;
      const list=p.faces[s];
      for(let i=0;i<list.length;i+=6){
        const fitted=fit&&fit.changed[i/6];
        if(!front&&!fitted)continue;
        const x=list[i],y=list[i+1],z=list[i+2];
        const sx=cx+x*X+y*Y+z*Z,sy=cy+x*A+y*B+z*C,sz=cz+x*dx+y*dy+z*dz;
        const code=highlight?p.shapes?.[x+p.size[0]*(y+p.size[1]*z)]:0;
        const tile=highlight?(code===1?12:code?5:14)*4369:paint?list[i+4]:list[i+3]*4369;
        if(fitted){
          skew(canvas,fit,i,pts,sx,sy,sz,a,scale,k,sgn,tile,list[i+5],cam);
          continue;
        }
        const l=Math.max(0,Math.ceil(sx+xmin-1e-6)),r=Math.min(w-1,Math.floor(sx+xmax+1e-6));
        const t=Math.max(0,Math.ceil(sy+ymin-1e-6)),b=Math.min(h-1,Math.floor(sy+ymax+1e-6));
        const tone=Math.min(255,light*list[i+5]|0);
        for(let row=t;row<=b;row++){
          const du=(row-sy)*iuy,dv=(row-sy)*ivy;
          let pos=row*w+l;
          for(let col=l;col<=r;col++,pos++){
            const u=du+(col-sx)*iux;
            if(u<-.00001||u>1.00001)continue;
            const v=dv+(col-sx)*ivx;
            if(v<-.00001||v>1.00001)continue;
            const d=sz+uz*u+vz*v;
            if(d<=depth[pos])continue;
            depth[pos]=d;
            const code=(tile>>>((u>=.5?4:0)+(v>=.5?8:0)))&15;
            out[pos]=LUT[code*256+tone];
          }
        }
      }
    }
  }
  ctx.putImageData(canvas.buf,0,0);
}

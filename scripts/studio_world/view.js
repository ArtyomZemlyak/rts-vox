/* WebGL 2 map view. Distances and all geometry, including the camera, are in dm.
   The retained colour + depth/command buffers serve picking and cursor previews.
   No second input controller, animation loop, network or per-map assumptions. */
(function(root) {
  "use strict";
  const clamp=(v,a,b)=>Math.max(a,Math.min(v,b));
  const dot=(a,b)=>a[0]*b[0]+a[1]*b[1]+a[2]*b[2];
  const unit=a=>a.map(x=>x/Math.hypot(...a));
  // Raking light crosses both the ground and the camera axis. A projection
  // aligned with the eye hides almost the entire cast shadow behind each tree.
  const sun=unit([-.92,.79,-.57]);
  const colors={
    0:[112,124,78],1:[131,111,79],2:[148,151,149],
    6:[114,127,139],7:[75,111,62],8:[156,95,65],10:[207,178,131]};
  // Beer-Lambert extinction per dm in shallow, mineral-rich water.
  const extinction=[.49,.291,.227];
  function shoreField(p,heights,boxes,weights,levels=null) {
    const [x0,z0]=fieldStart(p),c=p.cell;
    for(const o of boxes) {
      const u=o.dx*.5,w=o.dz*.5,y=o.y+o.dy;
      const a=Math.max(0,Math.floor((o.x-u-x0)/c)-1);
      const b=Math.min(p.cols-1,Math.ceil((o.x+u-x0)/c)+1);
      const d=Math.max(0,Math.floor((o.z-w-z0)/c)-1);
      const e=Math.min(p.rows-1,Math.ceil((o.z+w-z0)/c)+1);
      for(let j=d;j<=e;j++)for(let i=a;i<=b;i++){
        const k=j*p.cols+i;
        const dx=Math.max(0,Math.abs(x0+c*i-o.x)-u),dz=Math.max(0,Math.abs(z0+c*j-o.z)-w);
        const rim=Math.max(0,1-Math.hypot(dx,dz)/(c+4));
        const near=Math.max(0,1-Math.max(0,heights[k]-y)/5);
        weights[4*k]=Math.max(weights[4*k],Math.round(255*rim*near));
        if(levels&&rim>.1&&heights[k]-y<6&&heights[k]-y>-5)
          levels.set(k,Math.max(y,levels.get(k)??-Infinity));
      }
    }
  }
  const fieldStart=p=>(p.origin||[0,0]).map(v=>v+Math.floor(p.cell/2));
  function shoreDetail(p,s,levels,shapes) {
    if(!s.heightAt||!levels.size)return [];
    const [x0,z0]=fieldStart(p),c=p.cell,half=Math.floor(c/2);
    const out=[],tries=clamp(Math.round(c*c/23),1,32);
    // Thin native-scale ground cover anchored on the wet/dry transition.
    // No new placement commands, solids, artificial trees or hit identities.
    const stride=Math.ceil(levels.size/3200);
    let cursor=0;
    for(const [k,level] of levels) {
      if((cursor++)%stride!==0)continue;
      const u=x0+(k%p.cols)*c-half,v=z0+Math.floor(k/p.cols)*c-half;
      let seed=(Math.imul(u,73856093)^Math.imul(v,19349663))>>>0;
      const rand=()=>((seed=(Math.imul(seed,1664525)+1013904223)>>>0)/4294967296);
      const cover=.22+.75*rand();
      for(let n=0;n<tries;n++){
        const x=u+Math.floor(rand()*c),z=v+Math.floor(rand()*c),q=rand();
        if(q>cover||x<3||z<3||x>=p.size[0]-3||z>=p.size[2]-3)continue;
        const h=s.heightAt(x,z);
        if(!Number.isFinite(h)||h<level-1||h>level+3)continue;
        const grassy=h>=level&&s.grass?.[k]!==255&&rand()<.67;
        const key=grassy?"grass":rand()>.66?"crag_cap_q0":"crag_chip_q0";
        if(!shapes[key])continue;
        const radius=grassy?6.4:3.35,scale=.48+.82*rand();
        if(Math.abs(h-s.heightAt(x+2,z+2))>2||Math.abs(h-s.heightAt(x-2,z-2))>2)continue;
        const dy=(grassy?5.6:2.1)*scale;
        out.push({key,x,z,y:h-(grassy ? .065 : .4)*dy,dx:radius*scale,dy,dz:radius*scale*(.58+.43*rand()),
          center:grassy,ambient:true,yaw:Math.floor(rand()*4),index:-1,lod:.67+1.92*rand()});
      }
    }
    return out;
  }
  const number=(v,fallback)=>Number.isFinite(v)?v:fallback;

  function camera(p) {
    const [sx,sy,sz]=p.size, extent=Math.max(sx,sz), range=Math.hypot(sx,sy,sz)*1.15;
    let az,el,at,span;
    function home() {
      const f=p.focus||[];
      at=[number(f[0],sx*.5),number(f[1],p.level??sy*.25),number(f[2],sz*.5)];
      span=clamp(number(f[3],extent*.46),35,extent*2.3);
      az=-.48; el=.90;
    }
    home();
    function frame(width,height) {
      const h=Math.max(1,height), w=Math.max(1,width), k=span/h;
      const c=Math.cos(az),s=Math.sin(az),a=Math.cos(el),b=Math.sin(el);
      const right=[c,0,-s], up=[-s*b,a,-c*b], back=[s*a,b,c*a];
      const center=at.slice();
      const point=(px,py,depth)=>center.map((v,i)=>v+right[i]*(px-w*.5)*k+
        up[i]*(h*.5-py)*k+back[i]*(1-2*depth)*range);
      function plane(px,py,y=at[1]) {
        const t=point(px,py,.5);
        return t.map((v,i)=>v+(y-t[1])*back[i]/back[1]);
      }
      return {right,up,back,center,range,k,span,point,plane,width:w,height:h,
        matrix:matrix(right,up,back,center,w*k,h*k,range)};
    }
    function move(x,z) {
      at[0]=clamp(at[0]+x,0,sx); at[2]=clamp(at[2]+z,0,sz);
    }
    return {
      home,frame,
      showGroup([x,y,z,diameter],aspect) {
        at=[x,y,z];
        az=-.48; el=.90;
        span=Math.max(120,diameter*1.32/Math.min(1,Math.max(.25,aspect)));
      },
      top(){az=0;el=Math.PI/2;},
      orbit(dx,dy){az-=dx*.006;el=clamp(el+dy*.005,.23,Math.PI/2);},
      pan(dx,dy,f) {
        const a=f.plane(0,0),b=f.plane(dx,dy);move(a[0]-b[0],a[2]-b[2]);
      },
      zoom(delta,x,y,f,anchor) {
        const before=anchor||f.plane(x,y);
        span=clamp(span*Math.exp(clamp(delta*.0013,-2,2)),32,
          extent*Math.max(2.3,1.7*f.height/f.width));
        const after=frame(f.width,f.height).plane(x,y,before[1]);
        move(before[0]-after[0],before[2]-after[2]);
      }
    };
  }
  function matrix(right,up,back,center,width,height,range) {
    const out=new Float32Array(16);
    [right,up,back].forEach((a,i)=>{
      const s=[2/width,2/height,-1/range][i];
      for(let j=0;j<3;j++) out[j*4+i]=a[j]*s;
      out[12+i]=-dot(a,center)*s;
    });
    out[15]=1;
    return out;
  }
  function lightFrame(f,side,lo,hi) {
    const x=unit([sun[2],0,-sun[0]]);
    const y=[sun[1]*x[2],sun[2]*x[0]-sun[0]*x[2],-sun[1]*x[0]];
    // up = back cross right. Lock the origin to the shadow texel lattice.
    const size=Math.min(2*f.range,Math.hypot(f.width,f.height)*f.k*1.07+
      Math.min(f.range,hi-lo)*(.5+Math.abs(f.back[2])));
    const step=size/side;
    const center=f.center.slice();
    center[1]=(lo+hi)/2;
    for(const axis of [x,y]) {
      const v=dot(center,axis),d=Math.round(v/step)*step-v;
      for(let j=0;j<3;j++) center[j]+=d*axis[j];
    }
    return {matrix:matrix(x,y,sun,center,size,size,f.range),step};
  }
  function windowTiles(p,clip,lo,hi) {
    // Plane intersection at the lowest and highest Y encloses all height samples.
    // Work on a rectangular tile range. Vertices on the boundary stay identical
    // to the full terrain, including the half-cell margins.
    const det=clip[0]*clip[9]-clip[8]*clip[1],start=fieldStart(p);
    const limit=[Math.ceil((p.cols+1)/48),Math.ceil((p.rows+1)/48)];
    if(Math.abs(det)<1e-16)return [0,0,...limit];
    const low=limit.slice(),high=[0,0];
    for(const h of [lo,hi])for(const a of [-1,1])for(const b of [-1,1]){
      const u=a-clip[12]-h*clip[4],v=b-clip[13]-h*clip[5];
      const point=[(u*clip[9]-v*clip[8])/det,(v*clip[0]-u*clip[1])/det];
      for(let i=0;i<2;i++) {
        const t=Math.floor(((point[i]-start[i])/p.cell+1)/48);
        low[i]=Math.min(low[i],clamp(t-1,0,limit[i]));
        high[i]=Math.max(high[i],clamp(t+2,0,limit[i]));
      }
    }
    return [low[0]*48,low[1]*48,high[0]-low[0],high[1]-low[1]];
  }
  // One coarse tile covers 8x8 cells. Node 0 closes the half-cell margin
  // before the first terrain sample. Every finer grid contains its parent
  // vertices, and the same selected grid is used for casters and picking.
  const block=8, pageSize=1024, sampleLimit=294912;
  function commonStep(step,value) {
    let n=Math.abs(value);
    while(n) [step,n]=[n,step%n];
    return step;
  }
  function refinement(p,s) {
    if(p.interpolated===false||!s.heightAt)return [];
    const [x0,z0]=fieldStart(p),c=p.cell;
    const width=Math.ceil((p.cols+1)/block),height=Math.ceil((p.rows+1)/block);
    const options=new Map();
    function cover(x,z,u,w,spacing) {
      const a=clamp(Math.floor(((x-x0)/c+1)/block),0,width-1);
      const b=clamp(Math.floor(((z-z0)/c+1)/block),0,height-1);
      const d=clamp(Math.floor(((u-x0)/c+1)/block),0,width-1);
      const e=clamp(Math.floor(((w-z0)/c+1)/block),0,height-1);
      for(let j=b;j<=e;j++)for(let i=a;i<=d;i++){
        const key=j*width+i;
        const old=options.get(key);
        if(old){old.spacing=commonStep(old.spacing,spacing);continue;}
        const col=i*block,row=j*block;
        let lo=Infinity,hi=-Infinity;
        for(let r=Math.max(0,row-1);r<=Math.min(row+block-1,p.rows-1);r++)
          for(let k=Math.max(0,col-1);k<=Math.min(col+block-1,p.cols-1);k++){
            const h=s.heights[r*p.cols+k];lo=Math.min(lo,h);hi=Math.max(hi,h);
          }
        options.set(key,{key,col,row,spacing,
          x:x0+(col+block*.5-1)*c,z:z0+(row+block*.5-1)*c,
          y:(lo+hi)*.5,half:(hi-lo)*.5+128});
      }
    }
    // The signed patch lattice is node anchored, unlike the primary field.
    // The native land sampler already decoded, validated and cached the bytes.
    for(const r of p.relief||[]) {
      const [x,z]=r.origin;
      let pitch=commonStep(c,r.cell);
      // An odd translation can put actual patch nodes between every other
      // grade sample. Refine until the lattice includes that phase as well.
      pitch=commonStep(commonStep(pitch,x-x0),z-z0);
      cover(x-c,z-c,x+(r.size[0]-1)*r.cell+c,z+(r.size[1]-1)*r.cell+c,pitch);
    }
    // Resolve shallow shore contours even when no residual covers that bank.
    for(const [x,,z,u,,w] of s.water||[])cover(x-c,z-c,u+c,w+c,2);
    return [...options.values()];
  }
  function chooseDetail(p,f,candidates) {
    const a=f.matrix,radius=(.5*block+1)*p.cell;
    const active=new Map();
    for(const t of candidates) {
      const outside=k=>Math.abs(a[k]*t.x+a[k+4]*t.y+a[k+8]*t.z+a[k+12])>
        1.07+radius*(Math.abs(a[k])+Math.abs(a[k+8]))+Math.abs(a[k+4])*t.half;
      if(!outside(0)&&!outside(1))active.set(t.key,t);
    }
    let factor=1;
    if(active.size) {
      // Avoid over-tessellating a distant map. On zoom, preserve the original
      // 1, 2, 4 or 8 dm relief spacing as soon as screen size and budget allow.
      let spacing=p.cell;
      for(const t of active.values())spacing=commonStep(spacing,t.spacing);
      // Complete the last partial subdivision at close range, too. On a
      // five-dm grid four samples miss every fifth signed relief node.
      const target=Math.min(p.cell/spacing,16);
      while(factor<target&&p.cell/factor>1.3*1.6*f.k) {
        const next=Math.min(factor*2,target);
        if(active.size*(block*next+3)**2>sampleLimit)break;
        factor=next;
      }
    }
    if(factor===1)active.clear();
    return {factor,active};
  }
  function neighbours(p,id,active) {
    const stride=Math.ceil((p.cols+1)/block),column=id%stride;
    return +(!column||!active.has(id-1))+
      2*+(column===stride-1||!active.has(id+1))+
      4*+(!active.has(id-stride))+8*+(!active.has(id+stride));
  }
  function heightsPage(p,s,t,factor,mask,out) {
    const [x0,z0]=fieldStart(p),step=p.cell/factor,n=block*factor;
    let index=0;
    for(let j=-1;j<=n+1;j++){
      const z=clamp(z0+(t.row-1)*p.cell+Math.round(j*step),0,p.size[2]-1);
      for(let i=-1;i<=n+1;i++){
        const x=clamp(x0+(t.col-1)*p.cell+Math.round(i*step),0,p.size[0]-1);
        const h=s.heightAt(x,z);
        const band=Math.min(mask&1?i:n,mask&2?n-i:n,mask&4?j:n,mask&8?n-j:n);
        // A two-sample transition to the neighbouring coarse edge, without
        // adding a second surface, clipping, skirts or changes to physics.
        if(band>=2&&Number.isFinite(h))out[index++]=h;
        else {
          const ref=sample(p,s,x,z);
          out[index++]=band>0&&Number.isFinite(h)?(ref+h)*.5:ref;
        }
      }
    }
    return out;
  }
  function tilesForPass(p,view,active) {
    const [x,z,w,h]=view;
    const right=Math.min(p.cols+1,x+48*w),bottom=Math.min(p.rows+1,z+48*h);
    const stride=Math.ceil((p.cols+1)/block);
    const rows=[];
    for(let j=z;j<bottom;j+=block)for(let i=x;i<right;i+=block){
      if(!active.has(j/block*stride+i/block))rows.push(i,j,0,0,0);
    }
    return rows;
  }
  function sample(p,s,x,z) {
    const [x0,z0]=fieldStart(p);
    const u=clamp((x-x0)/p.cell,0,p.cols-1),v=clamp((z-z0)/p.cell,0,p.rows-1);
    const i=Math.floor(u),j=Math.floor(v),a=u-i,b=v-j;
    const k=i+j*p.cols,r=i+1<p.cols?1:0,t=j+1<p.rows?p.cols:0,h=s.heights;
    return (h[k]*(1-a)+h[k+r]*a)*(1-b)+(h[k+t]*(1-a)+h[k+t+r]*a)*b;
  }
  function stamp(m,c,y) {
    const [width,,depth]=m.size,k=c.scale,q=c.yaw;
    const ox=c.x-Math.floor((q%2?depth:width)*k/2),oz=c.z-Math.floor((q%2?width:depth)*k/2);
    return m.items.map(([x,a,z,u,b,w,mat,owner])=>{
      for(let i=0;i<q;i++) {
        const d=i%2?width:depth;
        [x,z,u,w]=[d-w,x,d-z,u];
      }
      if(owner) owner=owner.replace(/_q([0-3])$/,(_,v)=>"_q"+((Number(v)+q)%4));
      return [ox+x*k,y+a*k,oz+z*k,ox+u*k,y+b*k,oz+w*k,mat,owner,-1];
    });
  }
  const intersects=(a,b)=>a[0]<b[3]&&a[1]<b[4]&&a[2]<b[5]&&b[0]<a[3]&&b[1]<a[4]&&b[2]<a[5];
  function cut(b,air) {
    if(!intersects(b,air)) return [b];
    const rest=b.slice(),out=[];
    // Full width exterior front/back walls. Remaining faces surround the void.
    for(const i of [1,2,0]) {
      if(rest[i]<air[i]) {
        const slab=rest.slice(); slab[i+3]=rest[i]=air[i]; out.push(slab);
      }
      if(rest[i+3]>air[i+3]) {
        const slab=rest.slice(); slab[i]=rest[i+3]=air[i+3]; out.push(slab);
      }
    }
    return out;
  }
  function roof(rows,i) {
    const b=rows[i],id=b[7];
    let last=b,end=i+1;
    while(end<rows.length && end<i+6) {
      const q=rows[end];
      if(q[7]!==id || q[8]!==b[8] || q[1]!==last[4] || q[4]-q[1]>14 ||
         q[0]<last[0] || q[2]<last[2] || q[3]>last[3] || q[5]>last[5] ||
         (q[0]===last[0]&&q[2]===last[2]&&q[3]===last[3]&&q[5]===last[5])) break;
      last=q;end++;
    }
    const w=b[3]-b[0],d=b[5]-b[2],dx=w-last[3]+last[0],dz=d-last[5]+last[2];
    if(Math.max(dx,dz)<14) return null;
    const box=b.slice();box[4]=last[4];
    for(let j=end;j<rows.length;j++) {
      const q=rows[j];
      if(!intersects(box,q)) continue;
      if(!q[6] || 8*(Math.min(q[3],box[3])-Math.max(q[0],box[0]))*
         (Math.min(q[5],box[5])-Math.max(q[2],box[2]))>w*d) return null;
    }
    const hip=Math.min(dx,dz)>=16;
    return {box,key:(hip?"hip_":"gable_")+id,yaw:Number(hip?d>w:dz>dx),end};
  }
  function pose(b,original) {
    let key=b[7]||({2:"stone",3:"frame",4:"window",5:"door",6:"stone",12:"window"})[b[6]]||"stone";
    if(/_q[0-3]$/.test(key)) return [key.slice(0,-1)+"0",Number(key.at(-1))];
    const w=b[3]-b[0],h=b[4]-b[1],d=b[5]-b[2];
    if(key==="deck") return ["deck_center",Number(w>d)];
    if(!/^(?:wall|hangar|masonry)(_plain)?$|^brick$/.test(key))
      return [key,Number(d>w&&!["roof","zinc","stone","chimney"].includes(key))];
    if(h<10&&w>=16&&d>=16) return ["frame",0];
    // Canonical +Z points outside. A positive quarter here maps +X to +Z.
    const yaw=d>w ? (b[3]===original[3]&&b[0]>original[0]?3:1)
      : (b[2]===original[2]&&b[5]<original[5]?2:0);
    if(!key.endsWith("_plain")&&key!=="brick"&&
       (b[1]>original[1]+4 || h<26 || Math.max(w,d)<30)) key+="_plain";
    return [key,yaw];
  }
  // The same four physical blocks survive saving, stamping and map import.
  // Compare every edge relative to the stem, including material and owner.
  const sites=root?.StudioWorldSites||(typeof module!=="undefined"&&module.exports&&require("./sites.js"));
  function conifer(rows,i,templates) {
    const stem=rows[i],scale=(stem[3]-stem[0])/4;
    if(!Number.isInteger(scale)||scale<1||scale>3||
       (rows[i+4]?.[7]==="pine"&&rows[i+4][6]===4))return null;
    // The grove brush applies one deterministic vertical factor to all
    // four blocks at unit scale. Test that exact second profile, no epsilon.
    const grow=scale===1 ? sites?.treeGrowth?.(stem[0]+2,stem[2]+2)??100 : 100;
    for(const factor of grow===100?[100]:[100,grow])for(const [name,bounds] of templates) {
      if(bounds.length===4&&bounds.every((b,n)=>{
        const row=rows[i+n];
        if(row?.[7]!=="pine"||row[6]!==b[6])return false;
        for(let j=0;j<6;j++) {
          const raw=b[j]*scale;
          const delta=j%3===1?Math.floor((raw*factor+50)/100):raw;
          if(row[j]!==stem[j%3]+delta)return false;
        }
        return true;
      }))return name;
    }
    return null;
  }
  function treeKey(o,pixels,shapes) {
    const name=o.species;
    if(name) {
      if(o.key==="pine_trunk")return pixels>104?name+"_limbs":"pine_trunk";
      return pixels>104?name:pixels<21?name+"_far":name+"_mid";
    }
    if(o.key==="pine") {
      if(pixels<21&&shapes.pine_far)return "pine_far";
      if(pixels>104&&shapes.pine_close)return "pine_close";
    }
    return o.key;
  }
  function objects(rows,shapes,templates=[]) {
    const out=[],cuts=[];
    rows.forEach((r,i)=>{if(!r[6]) cuts.push(i);});
    function add(key,b,yaw=0,center=false) {
      const dx=b[3]-b[0],dy=b[4]-b[1],dz=b[5]-b[2];
      const x=b[0]+dx/2,z=b[2]+dz/2;
      out.push({key,x,y:b[1],z,dx,dy,dz,yaw,center,index:b[8]??-1});
    }
    for(let i=0;i<rows.length;i++) {
      const r=rows[i],key=r[7];
      if(!r[6]||r[6]===11) continue;
      if(key==="pine"&&r[6]===5) {
        let last=r,j=i+1;
        while(j<rows.length&&j<=i+3&&rows[j][7]==="pine"&&rows[j][6]===4&&rows[j][1]===last[4]) last=rows[j++];
        if(last!==r) {
          const b=rows[i+1].slice();b[1]=r[1];b[4]=last[4];b[8]=r[8];
          const yaw=((r[0]*73)^(r[2]*31))&3;
          add("pine_trunk",b,yaw,true);add("pine",b,yaw,true);
          if(j===i+4&&templates.length) {
            const name=conifer(rows,i,templates);
            if(name)out[out.length-1].species=out[out.length-2].species=name;
          }
          i=j-1;
          continue;
        }
      }
      if(key==="roof"||key==="zinc") {
        const group=roof(rows,i);
        if(group&&shapes[group.key]) {add(group.key,group.box,group.yaw);i=group.end-1;continue;}
      }
      let pieces=[r];
      for(const j of cuts) if(j>i&&intersects(r,rows[j])) pieces=pieces.flatMap(b=>cut(b,rows[j]));
      for(const b of pieces) {
        const [name,q]=pose(b,r);
        add(shapes[name]?name:(name==="deck_center"?"deck":name),b,q);
      }
    }
    return out;
  }
  // Group once at import. Each visible run is drawn directly from the static
  // instance buffer, including on camera motion and in the sun projection.
  function forestBatch(p) {
    const patches=new Map();
    let count=0;
    for(const [x,y,z,h] of p.trees||[]) {
      if(![x,y,z,h].every(Number.isFinite)||h<=0)continue;
      const a=Math.floor(x/384),b=Math.floor(z/384),key=a+","+b;
      let tile=patches.get(key);
      if(!tile) {
        tile={a,b,lo:Infinity,hi:-Infinity,tallest:0,items:[]};
        patches.set(key,tile);
      }
      const seed=(Math.imul(x,73856093)^Math.imul(z,19349663))>>>0;
      const w=Math.min(.61*h,p.scatteredForest===false?18:28);
      tile.items.push(x+.5,y,z+.5,65532,w,h,w,(seed>>>8)&3);
      tile.lo=Math.min(tile.lo,y-4);tile.hi=Math.max(tile.hi,y+h*1.08);
      tile.tallest=Math.max(tile.tallest,h);
      count++;
    }
    const tiles=Array.from(patches.values()).sort((a,b)=>a.b-b.b||a.a-b.a);
    const data=new Float32Array(count*8);
    let first=0;
    for(const tile of tiles) {
      tile.start=first;tile.count=tile.items.length/8;
      data.set(tile.items,first*8);
      delete tile.items;
      first+=tile.count;
    }
    return {tiles,data};
  }
  function treeRuns(tiles,clip,k,shift) {
    const runs=[];
    for(const t of tiles) {
      const x=t.a*384+192,z=t.b*384+192,y=(t.lo+t.hi)*.5,h=(t.hi-t.lo)*.5+shift;
      const outside=i=>Math.abs(clip[i]*x+clip[4+i]*y+clip[8+i]*z+clip[12+i])>
        1+218*(Math.abs(clip[i])+Math.abs(clip[8+i]))+h*Math.abs(clip[4+i]);
      if(outside(0)||outside(1))continue;
      const px=t.tallest/k;
      const level=px<6?0:px<21?1:px<84?2:3;
      const prev=runs.at(-1);
      if(prev&&prev.level===level&&prev.start+prev.count===t.start)prev.count+=t.count;
      else runs.push({start:t.start,count:t.count,level});
    }
    return runs;
  }
  function cluster(raw) {
    // Retain the actual horizontal fans (atlas cell 2), the low radial
    // branches and the two terminal leaders. No new vertex or billboard.
    const rows=new Float32Array(raw.buffer,raw.byteOffset,raw.byteLength/4);
    const output=new Uint8Array(raw.byteLength);
    let n=0;
    for(let i=0;i+54<=rows.length;i+=54) {
      let u=0,v=0,y=0;
      for(let j=i;j<i+54;j+=9) {u+=rows[j+6];v+=rows[j+7];y+=rows[j+1];}
      if((u<3&&v>3)||y<1.86||y>5.4) {
        output.set(raw.subarray(i*4,(i+54)*4),n);n+=216;
      }
    }
    return n&&rows.length%54===0?output.subarray(0,n):raw;
  }
  function roadField(p) {
    const active=(p.roads||[]).filter(r=>r.width>=2&&r.points?.length>1);
    const sx=p.size[0],sz=p.size[2],scale=Math.min(1,2048/Math.max(sx,sz));
    const w=active.length?Math.max(1,Math.ceil(sx*scale)):1;
    const h=active.length?Math.max(1,Math.ceil(sz*scale)):1;
    const pixels=new Uint8Array(w*h),dx=sx/w,dz=sz/h;
    for(const road of active) {
      const radius=Math.floor(road.width/2),margin=radius*1.4;
      let [x,z]=road.points[0];
      for(let i=1;i<road.points.length;i++){
        const [u,v]=road.points[i],a=u-x,b=v-z;
        const left=Math.max(0,Math.floor((Math.min(x,u)-margin)/dx));
        const right=Math.min(w-1,Math.floor((Math.max(x,u)+margin)/dx));
        const top=Math.max(0,Math.floor((Math.min(z,v)-margin)/dz));
        const bottom=Math.min(h-1,Math.floor((Math.max(z,v)+margin)/dz));
        for(let j=top;j<=bottom;j++)for(let k=left;k<=right;k++){
          const X=(k+.5)*dx-x,Z=(j+.5)*dz-z;
          const t=clamp((X*a+Z*b)/(a*a+b*b||1),0,1);
          const dist=Math.sqrt((X-t*a)**2+(Z-t*b)**2);
          const id=j*w+k;
          pixels[id]=Math.max(pixels[id],Math.round((1-dist/margin)*255));
        }
        x=u;z=v;
      }
    }
    return {pixels,w,h};
  }
  function bytes(data) {
    if(data instanceof Uint8Array) return data;
    if(typeof Uint8Array.fromBase64==="function") return Uint8Array.fromBase64(data);
    const raw=atob(data),out=new Uint8Array(raw.length);
    for(let i=0;i<raw.length;i++) out[i]=raw.charCodeAt(i);
    return out;
  }
  function meshData(src) {
    if(!Array.isArray(src)) {
      const raw=bytes(src);
      if(!raw.length||raw.length%108) throw Error("WKM3: incomplete triangle");
      return raw;
    }
    if(!src.length||src.length%3) throw Error("WKM3: incomplete vertex rows");
    const buffer=new ArrayBuffer(src.length*36),f=new Float32Array(buffer),u=new Uint32Array(buffer);
    for(let i=0;i<src.length;i++) {
      const v=src[i];
      for(let k=0;k<8;k++)f[i*9+k]=v[k];
      u[i*9+8]=v[8];
    }
    return new Uint8Array(buffer);
  }
  const header=`#version 300 es
precision highp float;
precision highp int;
precision highp sampler2D;
precision highp sampler2DShadow;
`;
  const world=`
uniform mat4 clip;
uniform vec2 first,extent;
uniform float cell;
uniform sampler2D grid;
float terrain(ivec2 ij) {
  return texelFetch(grid,clamp(ij,ivec2(0),textureSize(grid,0)-ivec2(1)),0).r;
}
float levelAt(vec2 p) {
  vec2 f=(p-first)/cell;ivec2 ij=ivec2(f);f=fract(max(f,vec2(0)));
  return mix(mix(terrain(ij),terrain(ij+ivec2(1,0)),f.x),
             mix(terrain(ij+ivec2(0,1)),terrain(ij+ivec2(1,1)),f.x),f.y);
}
`;
  const terrainVS=world+`
uniform ivec2 start;
uniform int across,subdivision;
uniform sampler2D pages;
layout(location=0) in vec4 patchOrigin;
layout(location=1) in float boundary;
layout(location=2) in float nodeID;
out vec3 wp,N;
out float cavity;
void main(){
  if(subdivision>1){
    int n=subdivision*8;
    ivec2 node=ivec2(int(nodeID)%(n+1),int(nodeID)/(n+1));
    int bits=int(boundary);
    bool endX=(node.x==0&&(bits&1)!=0)||(node.x==n&&(bits&2)!=0);
    bool endZ=(node.y==0&&(bits&4)!=0)||(node.y==n&&(bits&8)!=0);
    // Collapse hanging nodes onto their shared parent vertices. Neighbours
    // with equal resolution remain untouched, including across atlas pages.
    if(endX)node.y=((node.y+subdivision/2)/subdivision)*subdivision;
    if(endZ)node.x=((node.x+subdivision/2)/subdivision)*subdivision;
    ivec2 q=ivec2(patchOrigin.zw)+node+ivec2(1);
    float stepSize=cell/float(subdivision);
    vec2 pos=first+cell*(patchOrigin.xy-1.)+floor(stepSize*vec2(node)+.5);
    pos=clamp(pos,vec2(0.),extent);
    float y=texelFetch(pages,q,0).r;
    wp=vec3(pos.x,y,pos.y);
    float a=texelFetch(pages,q-ivec2(1,0),0).r,b=texelFetch(pages,q+ivec2(1,0),0).r;
    float c=texelFetch(pages,q-ivec2(0,1),0).r,d=texelFetch(pages,q+ivec2(0,1),0).r;
    float tl=texelFetch(pages,q+ivec2(-1,-1),0).r,tr=texelFetch(pages,q+ivec2(1,-1),0).r;
    float bl=texelFetch(pages,q+ivec2(-1,1),0).r,br=texelFetch(pages,q+ivec2(1,1),0).r;
    vec3 micro=vec3(3.*(a-b)+tl+bl-tr-br,10.*stepSize,3.*(c-d)+tl+tr-bl-br);
    float l=levelAt(pos-vec2(cell,0.)),r=levelAt(pos+vec2(cell,0.));
    float t=levelAt(pos-vec2(0.,cell)),v=levelAt(pos+vec2(0.,cell));
    vec3 wide=normalize(vec3(l-r,2.*cell,t-v));
    N=normalize(mix(wide,normalize(micro),(endX||endZ)?0.:.79));
    float nearDelta=(a+b+c+d-4.*y)/stepSize;
    float bowl=(l+r+t+v-4.*y)/cell;
    cavity=clamp(.14*nearDelta+.32*bowl,-.46,1.);
    gl_Position=clip*vec4(wp,1.);
    return;
  }
  ivec2 tile=subdivision==0?start+ivec2(gl_InstanceID%across,gl_InstanceID/across)*48:ivec2(patchOrigin.xy);
  int rowWidth=subdivision==0?49:9;
  int index=subdivision==0?gl_VertexID:int(nodeID);
  ivec2 id=tile+ivec2(index%rowWidth,index/rowWidth)-ivec2(1);
  vec2 pos=first+cell*vec2(id);
  ivec2 n=textureSize(grid,0);
  if(id.x<0)pos.x=0.;if(id.y<0)pos.y=0.;
  if(id.x>=n.x)pos.x=extent.x;if(id.y>=n.y)pos.y=extent.y;
  float y=terrain(id);
  wp=vec3(clamp(pos.x,0.,extent.x),y,clamp(pos.y,0.,extent.y));
  float a=terrain(id-ivec2(1,0)),b=terrain(id+ivec2(1,0));
  float c=terrain(id-ivec2(0,1)),d=terrain(id+ivec2(0,1));
  float tl=terrain(id+ivec2(-1,-1)),tr=terrain(id+ivec2(1,-1));
  float bl=terrain(id+ivec2(-1,1)),br=terrain(id+ivec2(1,1));
  // Smoothed height gradients retain crests without the diagonal of a quad.
  N=normalize(vec3(3.*(a-b)+tl+bl-tr-br,10.*cell,3.*(c-d)+tl+tr-bl-br));
  float inner=(a+b+c+d-4.*y)/cell;
  float rim=terrain(id+ivec2(4,0))+terrain(id-ivec2(4,0))+
    terrain(id+ivec2(0,4))+terrain(id-ivec2(0,4));
  float horizon=terrain(id+ivec2(11,0))+terrain(id-ivec2(11,0))+
    terrain(id+ivec2(0,11))+terrain(id-ivec2(0,11));
  float valley=.38*inner+.48*(rim-4.*y)/(4.*cell)+.41*(horizon-4.*y)/(11.*cell);
  cavity=clamp(valley,-.46,1.);
  gl_Position=clip*vec4(wp,1.);
}
`;
  const objectVS=`
layout(location=0) in vec3 pos;
layout(location=1) in vec3 normal;
layout(location=2) in vec2 uv;
layout(location=3) in uint paint;
layout(location=4) in vec4 center;
layout(location=5) in vec4 scale;
uniform mat4 clip;
uniform bool rooted,natural;
uniform sampler2D shifts;
uniform vec2 first;
uniform float cell;
out vec3 wp,N,tint;
out vec2 st;
flat out float command;
vec2 turn(vec2 p,float q) {
  if(q==1.) return vec2(-p.y,p.x);
  if(q==2.) return -p;
  if(q==3.) return vec2(p.y,-p.x);
  return p;
}
void main(){
  vec3 local=pos;
  if(!rooted) local.xz-=vec2(.5);
  local.xz=turn(local.xz,scale.w);
  wp=center.xyz+local*scale.xyz;
  if(natural){
    vec2 uv=((center.xz-first)/cell+.5)/vec2(textureSize(shifts,0));
    vec2 delta=texture(shifts,uv).rg;
    wp.y+=dot(delta,vec2(65280.,255.))-32768.;
  }
  vec3 n=normal;n.xz=turn(n.xz,scale.w);
  N=normalize(n/scale.xyz);
  tint=vec3((paint>>16u)&255u,(paint>>8u)&255u,paint&255u)/255.;
  if(rooted) tint*=.93+.12*fract(dot(center.xz,vec2(.0217,.0321)));
  command=center.w;st=uv;
  gl_Position=clip*vec4(wp,1.);
}
`;
  const lighting=`
uniform mat4 lightClip;
uniform vec3 sun,eye;
uniform float footprint,depthScale,airSpan;
uniform vec3 pivot;
uniform sampler2DShadow shadowMap;
uniform sampler2D weather;
in vec3 wp;
layout(location=0) out vec4 colour;
layout(location=1) out vec4 hit;
float shade(vec3 p,vec3 n){
  float face=clamp(dot(n,sun),0.,1.);
  vec3 uv=(lightClip*vec4(p+footprint*(n*.58+sun*.19),1.)).xyz*.5+.5;
  vec2 edge=min(uv.xy,1.-uv.xy);
  if(min(edge.x,edge.y)<=0.)return 1.;
  uv.z-=footprint*(.19+.78*(1.-face))*depthScale;
  vec2 u=vec2(1.02,.38)/vec2(textureSize(shadowMap,0));
  vec2 v=vec2(-u.y,u.x);
  float vis=(4.*texture(shadowMap,uv)+2.*(texture(shadowMap,uv+vec3(u,0.))+
    texture(shadowMap,uv-vec3(u,0.))+texture(shadowMap,uv+vec3(v,0.))+
    texture(shadowMap,uv-vec3(v,0.)))+texture(shadowMap,uv+vec3(u+v,0.))+
    texture(shadowMap,uv-vec3(u+v,0.))+texture(shadowMap,uv+vec3(u-v,0.))+
    texture(shadowMap,uv-vec3(u-v,0.)))/16.;
  return mix(1.,vis,smoothstep(0.,.045,min(edge.x,edge.y)));
}
vec3 light(vec3 rgb,vec3 n,float rough,float metal,float ao,float leaf){
  vec3 base=rgb*rgb;
  float sky=clamp(.55+.45*n.y,0.,1.);
  float ndl=dot(n,sun),nv=max(.08,dot(n,eye));
  vec3 h=normalize(eye+sun);
  float nh=clamp(dot(n,h),0.,1.);
  float a=pow(max(.23,rough),4.);
  float d=a/(3.14159*pow(1.+(a-1.)*nh*nh,2.));
  float k=(rough+1.)*(rough+1.)*.125;
  vec3 f0=mix(vec3(.045),base,metal);
  vec3 f=f0+(1.-f0)*pow(1.-clamp(dot(h,eye),0.,1.),5.);
  vec3 spec=f*d/(4.*mix(nv,1.,k)*mix(max(0.,ndl),1.,k));
  float direct=max(0.,ndl)+leaf*.35*max(0.,-ndl);
  vec3 incident=vec3(1.59,1.48,1.29)*direct*shade(wp,n);
  vec3 diffuse=base*(1.-metal*.78);
  vec3 ambient=mix(vec3(.125,.098,.073),vec3(.258,.347,.477),sky);
  vec3 radiance=(diffuse*ambient+f0*(.057+.136*sky+.23*metal))*ao+
     (diffuse+min(spec,vec3(1.9)))*incident*(.7+.3*ao);
  return radiance;
}
void finish(vec3 v,float cmd){
  // Gentle shoulder in linear light. Encode a 16-bit depth and a 16-bit owner.
  // Distance to the terrain along the view axis, evaluated before the display
  // shoulder. Keep the clear foreground and reserve haze for distant slopes.
  float travel=max(0.,dot(pivot-wp,eye)+.32*airSpan);
  float air=.185*(1.-exp(-.00034*travel));
  v=mix(v,vec3(.238,.342,.467),air);
  vec3 srgb=sqrt(max(vec3(0.),v*1.13/(1.+.78*v)));
  colour=vec4(srgb,1.);
  vec2 code=vec2(floor(gl_FragCoord.z*65535.+.5),cmd+1.);
  hit=vec4(mod(code,256.),floor(code/256.))/255.;
}
`;
  const terrainFS=world+lighting+`
uniform sampler2D ground,stone,dust,weights,loam,grassland,sandstone,cliffFace,basalt;
uniform bool scans;
uniform sampler2D roadField,gravel,asphalt;
uniform bool paved;
// Irregular fracture field in deformed world-space coordinates. The two
// closest joints supply a fading crevice signal, never a drawn cell outline.
vec3 joints(vec2 p,float footprintPx) {
  vec2 f=fract(p);
  ivec2 cellID=ivec2(floor(p));
  float a=9.,b=9.,m=0.;
  for(int j=-1;j<=1;j++)for(int i=-1;i<=1;i++){
    ivec2 q=ivec2(i,j);
    vec3 randoms=texelFetch(weather,(cellID+q)&ivec2(127),0).rgb;
    vec2 delta=vec2(q)+.063+.874*randoms.xy-f;
    float d=dot(delta,delta);
    if(d<a){b=a;a=d;m=randoms.z-.5;}
    else b=min(b,d);
  }
  float split=sqrt(b)-sqrt(a);
  float seam=1.-smoothstep(.00,.105+footprintPx,split);
  return vec3(m,seam,a);
}
in vec3 N;
in float cavity;
void main(){
  vec3 n=normalize(N);
  vec2 x=wp.xz;
  float pixel=max(length(dFdx(wp)),length(dFdy(wp)));
  float resolve=1.-smoothstep(.95,5.9,pixel);
  vec3 district=texture(weather,x/31700.).rgb-.5;
  vec3 field=texture(weather,(x+89.*district.xz)/6970.).rgb-.5;
  vec3 patchy=texture(weather,x/1230.).rgb-.5;
  vec2 uv=((x-first+min(5.,cell*.35)*(field.xy+patchy.yz))/cell+.5)/vec2(textureSize(grid,0));
  vec4 soil=texture(ground,uv);
  vec4 m=texture(weights,uv);
  float wet=m.r;
  float rockMask=clamp(m.b+m.a,0.,1.);
  float cliff=1.-smoothstep(.49,.939,n.y+field.g*.075);
  // Project sediment detail up the rock face as well as across the plateau.
  vec2 rockUV=(x+wp.y*vec2(.38,.81)+12.*field.xz)/64.;
  vec3 chip=texture(stone,rockUV).rgb;
  float variation=texture(dust,(x+patchy.xy*2.)/30.).g-.5;
  float blade=texture(weather,x/113.).r-.5;
  vec3 grain=(chip-.5)*.22+variation*.15;
  vec3 detail=vec3(0.);
  if(scans) {
    vec2 tu=(x+8.*field.xy+2.*patchy.xz)/46.;
    vec3 peat=texture(loam,tu).rgb-vec3(.39,.337,.248);
    vec3 turf=texture(grassland,tu.yx+vec2(.24,.86)).rgb-vec3(.407,.425,.29);
    vec3 sand=texture(sandstone,tu).rgb-vec3(.597,.527,.419);
    vec3 quarry=texture(basalt,tu).rgb-vec3(.324,.313,.322);
    vec3 face=texture(cliffFace,rockUV).rgb;
    detail=mix(peat,turf,soil.a)*(1.-clamp(m.g+m.b+m.a,0.,1.))+
      sand*m.g+(face-vec3(.47,.453,.418))*m.b+quarry*m.a;
    vec2 wall=vec2(dot(x,vec2(.72,.69)),wp.y+3.*patchy.z);
    vec3 basaltFace=texture(basalt,(wall+district.xy*20.)/63.).rgb;
    chip=mix(chip,mix(face,basaltFace,.38+.24*district.r),.72);
    grain*=.58;
  }
  vec3 earth=max(vec3(.025),soil.rgb+.74*detail);
  earth*=1.+.32*district.x+.21*field.z+.125*patchy.g+.087*blade+grain;
  float cover=soil.a*(1.-cliff);
  float turfMix=smoothstep(-.44,.48,field.x+district.z+.28*patchy.r);
  earth+=cover*mix(vec3(-.038,-.018,.018),vec3(.086,.067,.004),turfMix);
  // Warp both dimensions and combine oblique planes. Repetition along a
  // horizontal wall exaggerates the integer base field into equal stripes.
  vec2 planes=mat2(.812,-.584,.584,.812)*x+wp.y*vec2(.41,.63);
  planes+=47.*field.xz+8.*patchy.zy+76.*district.xy;
  vec3 seam=texture(weather,planes/vec2(4980.,3840.)).rgb-.5;
  vec3 crossGrain=texture(weather,(x.yx+wp.y*vec2(-.69,.37)+field.xy*28.)/2270.).rgb-.5;
  float stratum=smoothstep(-.46,.46,seam.x*.68+field.r*.48+crossGrain.g*.45+district.y*.47);
  float mineral=dot(chip,vec3(.213,.715,.072));
  vec3 cold=vec3(.326,.367,.411),warm=vec3(.518,.448,.391);
  vec3 rock=mix(cold,warm,stratum)*(.56+mineral*.98+.17*seam.y+.19*field.x);
  rock*=1.+.21*district.z+.116*patchy.x+.21*crossGrain.z;
  float exposed=cliff*(1.-.64*m.a);
  float groundStone=max(exposed,rockMask);
  vec3 base=mix(earth,rock,exposed);
  float cuts=0.;
  if(groundStone>.08&&resolve>0.) {
    vec2 axis=mat2(.837,-.547,.547,.837)*x+wp.y*vec2(-.31,.825);
    vec3 fracture=joints((axis+field.xy*12.+3.*patchy.yx)/vec2(31.,22.),pixel/26.);
    float signal=resolve*smoothstep(.08,.79,groundStone);
    float opening=smoothstep(-.28,.36,crossGrain.y+.45*field.g);
    cuts=signal*fracture.y*opening;
    base*=1.+signal*(.19*fracture.x+.071*fracture.z)-.34*cuts;
  }
  float wetness=clamp(wet+wet*(1.-wet)*(.86*patchy.y+1.48*crossGrain.z),0.,1.);
  float wash=smoothstep(.13,.8,wetness)*(1.-groundStone*.56);
  base*=mix(vec3(1.),vec3(.559,.687,.679),wash);
  if(wash>.06&&pixel<1.47) {
    vec3 grains=joints((x+2.*field.zx)/vec2(4.8,3.5),pixel/4.);
    float opacity=wash*(1.-smoothstep(.47,1.47,pixel));
    base*=1.+opacity*(.47*grains.x-.24*grains.y);
  }
  float shoulder=1.4*(1.-texture(roadField,wp.xz/extent).r);
  float way=shoulder+patchy.x*.065+blade*.042;
  float edge=max(.065,.67*fwidth(way));
  float lane=1.-smoothstep(.90-edge,1.08+edge,way);
  float rut=1.-smoothstep(.025,.078+edge,abs(shoulder-.34));
  vec2 roadUV=(x+field.yz*3.)/39.;
  vec3 chips=texture(gravel,roadUV).rgb;
  vec3 wear=texture(asphalt,roadUV.yx).rgb;
  vec3 road=paved?mix(wear,chips,.38+.42*smoothstep(.63,1.,way)):
    vec3(.47,.428,.366)*(1.+grain);
  base=mix(base,road*(1.+.14*field.z-.16*rut+.07*patchy.y),lane);
  vec2 relief=mix(.101*patchy.xz+.27*detail.xz,.208*seam.yz+.136*crossGrain.xz,cliff);
  relief+=resolve*(.115*patchy.yz*groundStone+.17*crossGrain.zx*wash);
  n=normalize(n+vec3(relief.x,-.17*cuts,relief.y));
  float occlusion=clamp(1.-.55*cavity,.44,1.14);
  float sunlight=1.-.18*smoothstep(.07,.48,district.y+.29*field.g);
  // Reserve a distinct code for terrain. Water, grass and existing objects
  // can also have a negative edit index.
  finish(light(base,n,.91-.38*wash,.0,occlusion,0.)*sunlight,65531.);
}
`;
  const objectFS=lighting+`
uniform sampler2D surface,normalMap,orm;
uniform bool cutout,detail,ghost,denied;
uniform vec2 finishRM;
uniform float glow;
in vec3 N,tint;
in vec2 st;
flat in float command;
void main(){
  vec4 tex=texture(surface,st);
  if(cutout&&tex.a<.36)discard;
  vec3 n=normalize(N);
  if(!gl_FrontFacing&&!cutout)n=-n;
  vec2 rm=finishRM;
  float ao=1.;
  if(detail) {
    vec2 s=dFdx(st),t=dFdy(st);
    vec3 dx=dFdx(wp),dy=dFdy(wp);
    float det=s.x*t.y-s.y*t.x;
    vec3 tangent=dx*t.y-dy*s.y;
    tangent-=n*dot(n,tangent);
    vec3 prop=texture(orm,st).rgb;
    vec2 xy=(texture(normalMap,st).rg*2.-1.)*.74;
    if(abs(det)>1e-12&&dot(tangent,tangent)>1e-18) {
      vec3 T=normalize(tangent)*sign(det),B=cross(n,T)*sign(det);
      n=normalize(n*sqrt(max(.08,1.-dot(xy,xy)))+T*xy.x+B*xy.y);
    }
    ao=mix(.33,1.,prop.r);
    rm=clamp(rm*prop.gb,vec2(.26,0.),vec2(1.));
  }
  vec3 base=tex.rgb*tint*(cutout?1.07:1.15);
  vec3 c=light(base,n,rm.x,rm.y,ao,cutout?1.:0.)+base*base*glow;
  if(ghost)c=denied?mix(c,vec3(.95,.15,.06),.63):mix(c,vec3(.035,.52,.36),.27);
  finish(c,command);
}
`;
  const waterVS=`
layout(location=4) in vec4 center;
layout(location=5) in vec4 scale;
uniform mat4 clip;
out vec3 wp;
flat out float command;
void main(){
  vec2 q=vec2(float(gl_VertexID&1),float(gl_VertexID>>1))-.5;
  wp=center.xyz+vec3(q.x,1.,q.y)*scale.xyz;command=center.w;
  gl_Position=clip*vec4(wp,1.);
}
`;
  const waterFS=world+lighting+`
flat in float command;
uniform sampler2D bed,bank,bottomZ;
uniform vec3 absorption;
// Estimate the reflected bank from the current map, including off-screen ground.
vec3 reflectedBank(vec3 ray,vec3 sky){
  float stepSize=max(2.,cell*.34);
  vec3 colour=sky;
  for(int i=0;i<10;i++){
    vec3 q=wp+ray*stepSize;
    if(any(lessThan(q.xz,vec2(0.)))||any(greaterThan(q.xz,extent)))break;
    float height=levelAt(q.xz);
    if(height>q.y){
      vec2 tuv=((q.xz-first)/cell+.5)/vec2(textureSize(grid,0));
      vec3 earth=textureLod(bank,tuv,0.).rgb;
      colour=mix(earth*earth*.68,sky,smoothstep(175.,520.,stepSize));
      break;
    }
    stepSize=stepSize*1.54+1.;
  }
  return colour;
}
void main(){
  // Project the visible bottom depth onto Y in this orthographic view.
  // This includes real signed relief at the chosen adaptive resolution.
  float z=texelFetch(bottomZ,ivec2(gl_FragCoord.xy),0).r;
  float depth=clamp((z-gl_FragCoord.z)*eye.y/depthScale,0.,80.);
  vec2 surface=wp.xz;
  vec2 flow=mat2(.87,.494,-.494,.87)*surface;
  vec3 swell=texture(weather,flow/vec2(2080.,807.)).rgb-.5;
  vec3 waves=swell+texture(weather,flow/vec2(700.,248.)).gbr-.5;
  vec2 ripple=vec2(.095*waves.x,.124*waves.z)*smoothstep(0.,1.,depth);
  vec3 n=normalize(vec3(ripple.x,1.,ripple.y));
  float nv=clamp(dot(n,eye),0.,1.);
  float fresnel=.033+.91*pow(1.-nv,4.);
  float vis=shade(wp,n);
  vec3 ray=reflect(-eye,n);
  vec3 dome=mix(vec3(.163,.362,.625),vec3(.64,.77,.85),pow(1.-max(.0,ray.y),2.));
  vec3 sky=reflectedBank(ray,dome);
  // Thickness matters in dm: a wadeable stream can be only two samples deep.
  // Account for the incident sunlight and the outgoing refracted path.
  float path=depth*(1./sqrt(.44+.56*nv*nv)+.85/sqrt(.44+.56*sun.y*sun.y));
  vec3 trans=exp(-absorption*path);
  vec3 floorRGB=texelFetch(bed,ivec2(gl_FragCoord.xy),0).rgb;
  vec3 floorLight=floorRGB*floorRGB/max(vec3(.28),1.13-.78*floorRGB*floorRGB);
  vec3 body=mix(vec3(.013,.248,.286),vec3(.004,.077,.123),smoothstep(.3,10.,depth));
  body*=mix(vec3(.33,.45,.62),vec3(.97,1.04,1.08),vis);
  body*=1.+.18*swell.g+.12*waves.r;
  vec3 underwater=mix(body,floorLight*.78,trans);
  vec3 c=mix(underwater,sky,fresnel);
  float rim=1.-smoothstep(.12,1.3,depth);
  float wash=smoothstep(.04,.52,waves.z+.32*swell.x);
  c=mix(c,vec3(.34,.445,.406)*(.44+.56*vis),rim*wash*.26);
  float glare=pow(clamp(dot(ray,sun),0.,1.),162.);
  c+=vis*glare*vec3(.86,.78,.58);
  // Top rectangles enclose their wet set. Dry corners remain on the terrain.
  if(depth<.055)discard;
  finish(mix(floorLight,c,smoothstep(.04,.54,depth)),command);
}
`;
  const fullVS=`
out vec2 uv;
void main() {
  uv=vec2(float((gl_VertexID<<1)&2),float(gl_VertexID&2));
  gl_Position=vec4(uv*2.-1.,0.,1.);
}
`;
  const fullFS=`
uniform sampler2D source,depthTex,reservations;
uniform vec4 brush,zoneGrid;
uniform vec3 center,across,up,ray;
in vec2 uv;
out vec4 colour;
void main(){
  float d=texture(depthTex,uv).r;
  vec3 rgb=texture(source,uv).rgb;
  vec2 s=1./vec2(textureSize(source,0));
  // Preserve fine foliage and texture detail, soften high-contrast silhouette steps.
  vec3 l=texture(source,uv-vec2(s.x,0.)).rgb,r=texture(source,uv+vec2(s.x,0.)).rgb;
  vec3 a=texture(source,uv-vec2(0.,s.y)).rgb,b=texture(source,uv+vec2(0.,s.y)).rgb;
  float edge=max(length(l-r),length(a-b));
  vec3 avg=length(l-r)>length(a-b)?(a+b)*.5:(l+r)*.5;
  rgb=mix(rgb,avg,smoothstep(.18,.54,edge)*.32);
  vec3 worldPos=center+across*(uv.x-.5)+up*(uv.y-.5)+ray*(1.-2.*d);
  float dist=length(worldPos.xz-brush.xy);
  float width=max(.035,fwidth(dist));
  if((zoneGrid.w>.5||brush.z>0.)&&d<1.){
    ivec2 g=ivec2(floor((worldPos.xz-zoneGrid.xy)/zoneGrid.z));
    ivec2 n=textureSize(reservations,0);
    bool outside=any(lessThan(g,ivec2(0)))||any(greaterThanEqual(g,n));
    bool locked=outside||texelFetch(reservations,clamp(g,ivec2(0),n-1),0).r>0.;
    vec3 warn=vec3(1.,.46,.22);
    if(locked&&zoneGrid.w>.5){
      float stripe=abs(fract((gl_FragCoord.x+gl_FragCoord.y)/14.)-.5);
      rgb=mix(rgb,warn,.18+.29*(1.-smoothstep(.035,.157,stripe)));
    }
    if(brush.z>0.){
      float ring=1.-smoothstep(width*.48,width*1.75,abs(dist-brush.z));
      float inside=1.-smoothstep(brush.z,brush.z+width,dist);
      vec3 ink=locked?warn:brush.w>.5?vec3(.28,.77,.98):vec3(.88,.94,.65);
      rgb=mix(rgb,ink,max((locked?.42:.115)*inside,.9*ring));
    }
  }
  colour=vec4(rgb,1.);
  gl_FragDepth=d;
}
`;
  function program(g,vs,fs) {
    const id=g.createProgram();
    for(const [type,src] of [[g.VERTEX_SHADER,vs],[g.FRAGMENT_SHADER,fs]]) {
      const sh=g.createShader(type);
      g.shaderSource(sh,header+src);g.compileShader(sh);
      if(!g.getShaderParameter(sh,g.COMPILE_STATUS)) throw Error(g.getShaderInfoLog(sh));
      g.attachShader(id,sh);g.deleteShader(sh);
    }
    g.linkProgram(id);
    if(!g.getProgramParameter(id,g.LINK_STATUS)) throw Error(g.getProgramInfoLog(id));
    const locations=new Map();
    function loc(key) {
      if(!locations.has(key)) locations.set(key,g.getUniformLocation(id,key));
      return locations.get(key);
    }
    return {
      id,use(){g.useProgram(id);},
      mat:(k,v)=>g.uniformMatrix4fv(loc(k),false,v),
      i:(k,x)=>g.uniform1i(loc(k),x),
      f:(k,x)=>g.uniform1f(loc(k),x),
      v2:(k,x,y)=>g.uniform2f(loc(k),x,y),
      i2:(k,x,y)=>g.uniform2i(loc(k),x,y),
      v3:(k,v)=>g.uniform3fv(loc(k),v),
      v4:(k,v)=>g.uniform4fv(loc(k),v),
      tex(k,slot,tex) {
        g.activeTexture(g.TEXTURE0+slot);g.bindTexture(g.TEXTURE_2D,tex);
        g.uniform1i(loc(k),slot);
      }
    };
  }
  function create(canvas,p) {
    const g=canvas.getContext("webgl2",{alpha:false,antialias:false,depth:true});
    if(!g) throw Error("Для объёмного вида карты включите WebGL 2.");
    const cam=camera(p);
    const shapes=p.shapes||{}, finish=p.finish||{}, maps=p.textures||{};
    const templates=Object.entries(maps.pine?.profiles||{}).filter(([name])=>
      ["","_mid","_far","_limbs"].every(suffix=>shapes[name+suffix]));
    const T=g.TEXTURE_2D, FB=g.FRAMEBUFFER, COLOR=g.COLOR_ATTACHMENT0;
    const textures=new Set(),arrays=[],buffers=[],fbos=[];
    const programs=[];
    const build=(vs,fs)=>{const q=program(g,vs,fs);programs.push(q);return q;};
    const earth=build(terrainVS,terrainFS),dry=build(terrainVS,"void main(){}");
    const asset=build(objectVS,objectFS);
    const shade=build(objectVS,`
      uniform bool cutout;
      uniform sampler2D surface;
      in vec2 st;
      void main(){if(cutout&&texture(surface,st).a<.36)discard;}`);
    const lake=build(waterVS,waterFS),present=build(fullVS,fullFS);
    const stroke=build(`
      layout(location=0) in vec3 pos;
      uniform mat4 clip;
      void main(){gl_Position=clip*vec4(pos,1.);gl_Position.z-=.00015;}`,`
      out vec4 ink;
      void main(){ink=vec4(.62,.92,.88,1.);}`);
    const limit=g.getParameter(g.MAX_TEXTURE_SIZE);
    if(Math.max(p.cols,p.rows)>limit) throw Error("Сетка превышает размер текстуры WebGL.");
    const side=Math.min(2048,limit);
    function tex(w,h,data=null,mode=g.LINEAR,kind=g.RGBA8,wrap=false) {
      const id=g.createTexture();textures.add(id);
      g.bindTexture(T,id);
      const depth=kind===g.DEPTH_COMPONENT24;
      g.texImage2D(T,0,kind,w,h,0,depth?g.DEPTH_COMPONENT:kind===g.R32F?g.RED:g.RGBA,
        depth?g.UNSIGNED_INT:kind===g.R32F?g.FLOAT:g.UNSIGNED_BYTE,data);
      g.texParameteri(T,g.TEXTURE_MIN_FILTER,mode);
      g.texParameteri(T,g.TEXTURE_MAG_FILTER,mode===g.NEAREST?mode:g.LINEAR);
      for(const k of [g.TEXTURE_WRAP_S,g.TEXTURE_WRAP_T])
        g.texParameteri(T,k,wrap?g.REPEAT:g.CLAMP_TO_EDGE);
      if(mode===g.LINEAR_MIPMAP_LINEAR) g.generateMipmap(T);
      return id;
    }
    const repeat=(n,a)=>tex(n,n,a,g.LINEAR_MIPMAP_LINEAR,g.RGBA8,true);
    function target() {
      const id=g.createFramebuffer();fbos.push(id);g.bindFramebuffer(FB,id);return id;
    }
    function checkTarget() {
      if(g.checkFramebufferStatus(FB)!==g.FRAMEBUFFER_COMPLETE) throw Error("Недоступен буфер 3D-вида.");
    }
    const flat=repeat(1,new Uint8Array([224,221,210,255]));
    const fallback={color:flat,normal:flat,orm:flat,detail:false};
    const surfaces=new Map();
    function surface(tag) {
      if(surfaces.has(tag))return surfaces.get(tag);
      const src=maps[tag];if(!src)return fallback;
      const n=src.side,rgba=bytes(src.rgba);
      if(rgba.length!==4*n*n)throw Error("WPK3: "+tag);
      const t={...fallback,color:repeat(n,rgba)};
      if(src.detail?.maps?.length) {
        const xy=new Uint8Array(n*n*4),orm=new Uint8Array(n*n*4);
        const packed=bytes(src.detail.maps[0]);
        if(packed.length!==5*n*n)throw Error("WPK3 ORM: "+tag);
        for(let j=0,k=0;j<xy.length;j+=4,k+=5) {
          xy[j]=packed[k];xy[j+1]=packed[k+1];xy[j+3]=255;
          orm[j]=packed[k+2];orm[j+1]=packed[k+3];orm[j+2]=packed[k+4];orm[j+3]=255;
        }
        t.normal=repeat(n,xy);t.orm=repeat(n,orm);t.detail=true;
      }
      surfaces.set(tag,t);return t;
    }
    function material(key) {
      const id=key==="pine_close"?"pine":key;
      const flags=finish[id];
      let tag=["sand","masonry","roof","metal","deck","bark","pine","stone","windows","rubble","sheet","cobble","concrete"][flags?.[2]];
      if(!tag) tag=/^pine_trunk|^shore_(log|branch|root|snag|stump)/.test(id)?"bark":
        /^(pine|grass|shrub)/.test(id)?"pine":/^(arc_g_|window)/.test(id)?"windows":
        /^(crag|shore|stone)/.test(id)?"stone":/^(arc_c|wall|deck|masonry|pier)/.test(id)?"concrete":"metal";
      if(!maps[tag]) tag=({sheet:"metal",roof:"metal",masonry:"concrete",deck:"concrete"})[tag]||tag;
      const rm=flags||maps[tag]?.detail?.finish?.[id]||[.79,tag==="metal" ? .62 : 0];
      return {tag,rough:rm[0],metal:rm[1],alpha:!!(flags?.[3]&1)||tag==="pine",
        glow:(flags?.[3]&2) ? .25 : 0,noshadow:!!(flags?.[3]&4)};
    }
    for(const tag of Object.keys(maps))surface(tag);
    const grain=new Uint8Array(128*128*4);
    let seed=0x74c1b;
    for(let i=0;i<grain.length;i++) {
      seed=(Math.imul(seed,1664525)+1013904223)>>>0;grain[i]=seed>>>24;
    }
    const weather=repeat(128,grain);
    const height=tex(p.cols,p.rows,null,g.NEAREST,g.R32F);
    const ground=tex(p.cols,p.rows);
    const pixels=new Uint8Array(p.cols*p.rows*4);
    const weights=tex(p.cols,p.rows);
    const wood=forestBatch(p);
    const shifts=tex(p.cols,p.rows);
    const roads=roadField(p);
    const roadTex=g.createTexture();textures.add(roadTex);g.bindTexture(T,roadTex);
    g.pixelStorei(g.UNPACK_ALIGNMENT,1);
    g.texImage2D(T,0,g.R8,roads.w,roads.h,0,g.RED,g.UNSIGNED_BYTE,roads.pixels);
    g.pixelStorei(g.UNPACK_ALIGNMENT,4);
    g.texParameteri(T,g.TEXTURE_MIN_FILTER,g.LINEAR);
    g.texParameteri(T,g.TEXTURE_MAG_FILTER,g.LINEAR);
    for(const axis of [g.TEXTURE_WRAP_S,g.TEXTURE_WRAP_T])g.texParameteri(T,axis,g.CLAMP_TO_EDGE);
    const reservations=g.createTexture();textures.add(reservations);
    g.bindTexture(T,reservations);
    g.texParameteri(T,g.TEXTURE_MIN_FILTER,g.NEAREST);
    g.texParameteri(T,g.TEXTURE_MAG_FILTER,g.NEAREST);
    g.texStorage2D(T,1,g.R8,p.cols,p.rows);
    const offsets=new Uint8Array(pixels.length);
    let before=p.heights?.length===p.cols*p.rows?p.heights:null,maxShift=0;
    const terrainBlend=new Uint8Array(pixels.length);
    const tiles=["steppe_loam","meadow_turf","dry_sand","sedimentary_cliff","quarry_basalt"];
    const scans=tiles.every(key=>maps[key]);
    const shadow=target(),sunDepth=tex(side,side,null,g.LINEAR,g.DEPTH_COMPONENT24);
    g.texParameteri(T,g.TEXTURE_COMPARE_MODE,g.COMPARE_REF_TO_TEXTURE);
    g.texParameteri(T,g.TEXTURE_COMPARE_FUNC,g.LEQUAL);
    g.framebufferTexture2D(FB,g.DEPTH_ATTACHMENT,T,sunDepth,0);
    g.drawBuffers([g.NONE]);g.readBuffer(g.NONE);checkTarget();
    const scene=target(),bottomTarget=target();
    let image,hit,depth,bed,floorZ,width=0,heightPX=0;
    function resize(w,h) {
      if(width===w&&heightPX===h)return;
      width=canvas.width=w;heightPX=canvas.height=h;
      for(const x of [image,hit,depth,bed,floorZ]) if(x){textures.delete(x);g.deleteTexture(x);}
      g.bindFramebuffer(FB,scene);
      image=tex(w,h);hit=tex(w,h,null,g.NEAREST);
      depth=tex(w,h,null,g.NEAREST,g.DEPTH_COMPONENT24);
      bed=null;floorZ=null;
      g.framebufferTexture2D(FB,COLOR,T,image,0);
      g.framebufferTexture2D(FB,COLOR+1,T,hit,0);
      g.framebufferTexture2D(FB,g.DEPTH_ATTACHMENT,T,depth,0);
      g.drawBuffers([COLOR,COLOR+1]);g.readBuffer(COLOR);checkTarget();
    }
    function vao(){
      const id=g.createVertexArray();arrays.push(id);g.bindVertexArray(id);return id;
    }
    function buffer(target=g.ARRAY_BUFFER,data=null) {
      const id=g.createBuffer();buffers.push(id);g.bindBuffer(target,id);
      if(data)g.bufferData(target,data,g.STATIC_DRAW);
      return id;
    }
    function attr(i,n,stride,offset) {
      g.enableVertexAttribArray(i);
      g.vertexAttribPointer(i,n,g.FLOAT,false,stride,offset);
    }
    const pages=tex(pageSize,pageSize,null,g.NEAREST,g.R32F);
    let candidates=[],plan=null,cacheLevel=0,margin=[];
    const cache=new Map(),levels=new Map();
    function detailPlan(f) {
      const selected=chooseDetail(p,f,candidates);
      const {active,factor}=selected;
      if(!active.size)return selected;
      if(cacheLevel!==factor){cache.clear();cacheLevel=factor;}
      const stride=block*factor+3,n=Math.floor(pageSize/stride);
      if(cache.size+active.size>n*n)cache.clear();
      let scratch;
      const instances=[];
      g.activeTexture(g.TEXTURE0+15);g.bindTexture(T,pages);
      for(const t of active.values()) {
        const mask=neighbours(p,t.key,active),key=t.key*16+mask;
        let slot=cache.get(key);
        if(!slot) {
          slot=[cache.size%n*stride,Math.floor(cache.size/n)*stride];
          scratch??=new Float32Array(stride*stride);
          heightsPage(p,state,t,factor,mask,scratch);
          g.texSubImage2D(T,0,slot[0],slot[1],stride,stride,g.RED,g.FLOAT,scratch);
          cache.set(key,slot);
        }
        instances.push(t.col,t.row,...slot,mask);
      }
      selected.rows=instances;
      return selected;
    }
    function drawChunk(prog,factor,rows) {
      if(!rows.length)return;
      const n=block*factor;
      if(!levels.has(n)) {
        const id=vao(),vbo=buffer();
        attr(0,4,20,0);attr(1,1,20,16);
        g.vertexAttribDivisor(0,1);g.vertexAttribDivisor(1,1);
        buffer(g.ARRAY_BUFFER,Float32Array.from({length:(n+1)**2},(_,i)=>i));
        attr(2,1,4,0);
        const idx=new Uint16Array(n*n*6);
        for(let j=0,k=0;j<n;j++)for(let i=0;i<n;i++) {
          const a=j*(n+1)+i;
          idx[k++]=a;idx[k++]=a+n+1;idx[k++]=a+1;
          idx[k++]=a+1;idx[k++]=a+n+1;idx[k++]=a+n+2;
        }
        buffer(g.ELEMENT_ARRAY_BUFFER,idx);
        levels.set(n,{id,vbo});
      }
      const {id,vbo}=levels.get(n);
      g.bindVertexArray(id);g.bindBuffer(g.ARRAY_BUFFER,vbo);
      g.bufferData(g.ARRAY_BUFFER,new Float32Array(rows),g.STREAM_DRAW);
      prog.i("subdivision",factor);
      g.drawElementsInstanced(g.TRIANGLES,6*n*n,g.UNSIGNED_SHORT,0,rows.length/5);
    }
    const tile=vao(),indices=new Uint16Array(48*48*6);
    for(let r=0,k=0;r<48;r++)for(let c=0;c<48;c++) {
      const i=c+r*49;
      indices[k++]=i;indices[k++]=i+49;indices[k++]=i+1;
      indices[k++]=i+1;indices[k++]=i+49;indices[k++]=i+50;
    }
    buffer(g.ELEMENT_ARRAY_BUFFER,indices);
    const instanceBuffer=buffer(),treeBuffer=buffer(g.ARRAY_BUFFER,wood.data);
    function instances() {
      g.bindBuffer(g.ARRAY_BUFFER,instanceBuffer);
      attr(4,4,32,0);attr(5,4,32,16);
      g.vertexAttribDivisor(4,1);g.vertexAttribDivisor(5,1);
    }
    const waterArray=vao();instances();
    const line=vao(),lineBuffer=buffer();attr(0,3,12,0);
    const meshes=new Map();
    function mesh(key) {
      if(meshes.has(key))return meshes.get(key);
      const source=key==="cluster"?"pine_far":key;
      if(!shapes[source])throw Error("В библиотеке WKM3 отсутствует "+source);
      const data=key==="cluster"?cluster(meshData(shapes[source])):meshData(shapes[source]);
      const id=vao();
      buffer(g.ARRAY_BUFFER,data);
      attr(0,3,36,0);attr(1,3,36,12);attr(2,2,36,24);
      g.enableVertexAttribArray(3);g.vertexAttribIPointer(3,1,g.UNSIGNED_INT,36,32);
      instances();
      const m={id,count:data.byteLength/36,...material(source)};
      meshes.set(key,m);return m;
    }
    g.disable(g.DITHER);g.enable(g.DEPTH_TEST);g.depthFunc(g.LEQUAL);
    const first=fieldStart(p),size=p.size;
    let showZones=false,ghostStamp=null,siteError="";
    let state,placed=[],water=[],lo,hi,brush=null,queue=0,dirty=true,lastFrame=null;
    function upload(s) {
      lo=Infinity;hi=-Infinity;maxShift=0;
      if(!before)before=s.originalHeights||s.heights.slice();
      // Keep the grass mask and moist bank coverage in separate channels.
      for(let i=0,j=0;i<p.cols*p.rows;i++,j+=4) {
        const h=s.heights[i];
        if(!Number.isFinite(h))throw Error("Неверная высота поля.");
        if(h>hi)hi=h;if(h<lo)lo=h;
        if(wood.tiles.length) {
          const delta=Math.round(h-before[i]);
          maxShift=Math.max(maxShift,Math.abs(delta));
          offsets[j]=(delta+32768)>>8;
          offsets[j+1]=(delta+32768)&255;
        }
        const mat=s.materials[i],c=colors[mat]||colors[0],g=s.grass?.[i]||0;
        const density=g===255?0:g?g*.01:mat===7 ? .84 : mat===0 ? .46 : 0;
        const cover=g===255&&(mat===7||mat===0)?[133,114,78]:c;
        const t=(g&&g!==255) ? .83*density : 0;
        for(let k=0;k<3;k++)pixels[j+k]=Math.round(cover[k]*(1-t)+colors[7][k]*t);
        pixels[j+3]=Math.round(255*density);
        terrainBlend[j]=0;
        terrainBlend[j+1]=mat===10?255:0;
        terrainBlend[j+2]=mat===6||mat===2?255:0;
        terrainBlend[j+3]=mat===8?255:0;
      }
      const levelsNow=new Map();
      shoreField(p,s.heights,water,terrainBlend,levelsNow);
      margin=shoreDetail(p,s,levelsNow,shapes);
      for(const o of placed) hi=Math.max(hi,o.y+o.dy);
      if(wood.tiles.length) {
        for(const t of wood.tiles)hi=Math.max(hi,t.hi+maxShift);
        g.bindTexture(T,shifts);
        g.texSubImage2D(T,0,0,0,p.cols,p.rows,g.RGBA,g.UNSIGNED_BYTE,offsets);
      }
      g.activeTexture(g.TEXTURE0);
      g.bindTexture(T,height);g.texSubImage2D(T,0,0,0,p.cols,p.rows,g.RED,g.FLOAT,s.heights);
      g.bindTexture(T,ground);g.texSubImage2D(T,0,0,0,p.cols,p.rows,g.RGBA,g.UNSIGNED_BYTE,pixels);
      g.bindTexture(T,weights);g.texSubImage2D(T,0,0,0,p.cols,p.rows,g.RGBA,g.UNSIGNED_BYTE,terrainBlend);
    }
    function bindField(prog,clip) {
      prog.use();prog.mat("clip",clip);
      prog.v2("first",...first);prog.v2("extent",size[0],size[2]);
      prog.f("cell",p.cell);prog.tex("grid",0,height);
    }
    function light(prog,f,l) {
      prog.mat("lightClip",l.matrix);prog.v3("sun",sun);prog.v3("eye",f.back);
      prog.v3("pivot",f.center);prog.f("airSpan",f.span);
      prog.f("footprint",l.step);prog.f("depthScale",.5/f.range);
      prog.tex("shadowMap",1,sunDepth);prog.tex("weather",2,weather);
    }
    function terrainPass(f,l,depthOnly) {
      const prog=depthOnly?dry:earth;
      bindField(prog,depthOnly?l.matrix:f.matrix);
      if(!depthOnly) {
        light(prog,f,l);
        prog.tex("ground",3,ground);prog.tex("stone",4,surface("stone").color);
        prog.tex("dust",5,surface("sand").color);
        prog.i("scans",+scans);prog.tex("weights",6,weights);
        prog.tex("roadField",12,roadTex);prog.i("paved",+(!!maps.road_gravel&&!!maps.weathered_road));
        prog.tex("gravel",13,surface("road_gravel").color);
        prog.tex("asphalt",14,surface("weathered_road").color);
        ["loam","grassland","sandstone","cliffFace","basalt"].forEach((tag,i)=>
          prog.tex(tag,7+i,surface(tiles[i]).color));
      }
      // Index 0 and n+1 close the half-cell margins at the physical map edge.
      const [x,z,across,rows]=windowTiles(p,depthOnly?l.matrix:f.matrix,lo,hi);
      if(!across||!rows)return;
      prog.i2("start",x,z);prog.i("across",across);
      prog.tex("pages",15,pages);
      if(plan.active.size) {
        drawChunk(prog,1,tilesForPass(p,[x,z,across,rows],plan.active));
        drawChunk(prog,plan.factor,plan.rows);
      } else {
        prog.i("subdivision",0);
        g.bindVertexArray(tile);
        g.drawElementsInstanced(g.TRIANGLES,indices.length,g.UNSIGNED_SHORT,0,across*rows);
      }
    }
    const visible=(f,o)=>{
      const x=o.x-f.center[0],y=o.y+.5*o.dy-f.center[1],z=o.z-f.center[2];
      const r=(o.dx+o.dz+o.dy)*.65;
      return Math.abs(x*f.right[0]+z*f.right[2])<=f.k*f.width*.5+r &&
        Math.abs(x*f.up[0]+y*f.up[1]+z*f.up[2])<=f.span*.5+r;
    };
    function foliage(f,emit) {
      if(f.k>2.6||!shapes.grass)return;
      const r=Math.min(1100,Math.hypot(f.width,f.height)*f.k*.58);
      const step=10,reach=Math.floor(r/step);
      for(let i=-reach;i<=reach;i++)for(let j=-reach;j<=reach;j++) {
        const dist=Math.hypot(i,j)/reach;
        if(dist>=1) continue;
        const a=Math.floor(f.center[0]/step)+i,b=Math.floor(f.center[2]/step)+j;
        let seed=Math.imul(a,73856093)^Math.imul(b,19349663);
        seed=Math.imul(seed^(seed>>>16),0x21f0aaad);
        seed=Math.imul(seed^(seed>>>15),0x735a2d97);
        const x=(a+(seed&255)/255)*step,z=(b+((seed>>8)&255)/255)*step;
        if(x<0||z<0||x>=size[0]||z>=size[2])continue;
        const row=Math.round((z-first[1])/p.cell),col=Math.round((x-first[0])/p.cell);
        if(row<0||col<0||row>=p.rows||col>=p.cols)continue;
        if(roads.pixels[Math.floor(z*roads.h/size[2])*roads.w+Math.floor(x*roads.w/size[0])]>70)continue;
        const q=row*p.cols+col;
        const t=pixels[q*4+3]/255;
        if((seed>>>24)/255>=t*Math.min(1,4*(1-dist))*Math.min(1,2.6-f.k))continue;
        if(terrainBlend[q*4]>89)continue;
        const h=state.heightAt?.(Math.floor(x),Math.floor(z))??sample(p,state,x,z);
        const scale=.7+.57*((seed>>16)&255)/255;
        if(Math.abs(h-sample(p,state,x+5,z+5))>3)continue;
        emit({key:"grass",x,y:h-.3,z,dx:6*scale,dy:3.9*scale,dz:6*scale,
          yaw:(seed>>19)&3,center:true,index:-1});
      }
    }
    function batches(f,list,mode) {
      const groups=new Map();
      function push(o) {
        if(mode!=="shadow"&&!visible(f,o))return;
        const pixels=o.dy/f.k;
        const key=treeKey(o,pixels,shapes);
        let b=groups.get(key);
        if(!b) {b={center:o.center,rows:[]};groups.set(key,b);}
        // Reserve 65534 for an existing solid. A stroke behind it cannot
        // be erased through the front panel. Grass cards inherit the field.
        const index=o.index<0&&!o.ambient&&o.key!=="grass"?65533:o.index;
        b.rows.push(o.x,o.y,o.z,index,o.dx,o.dy,o.dz,o.yaw);
      }
      for(const o of list) push(o);
      if(mode!=="ghost"&&f.k<2.6) {
        let pebbles=0;
        for(const o of margin) {
          if(o.lod<f.k||!visible(f,o))continue;
          if(!o.center&&++pebbles>360)continue;
          push(o);
        }
      }
      if(mode==="scene")foliage(f,push);
      return groups;
    }
    function issue(a,values) {
      g.bindVertexArray(a);g.bindBuffer(g.ARRAY_BUFFER,instanceBuffer);
      g.bufferData(g.ARRAY_BUFFER,new Float32Array(values),g.STREAM_DRAW);
    }
    function drawObjects(f,l,list,mode) {
      const casting=mode==="shadow",prog=casting?shade:asset;
      prog.use();prog.mat("clip",casting?l.matrix:f.matrix);
      if(!casting){
        light(prog,f,l);
        prog.i("ghost",+(mode==="ghost"));prog.i("denied",+!!siteError);
      }
      prog.i("natural",0);
      prog.tex("shifts",6,shifts);
      prog.v2("first",...first);prog.f("cell",p.cell);
      for(const [key,b] of batches(f,list,mode)) {
        const m=mesh(key);
        if(casting&&m.noshadow) continue;
        const t=surface(m.tag);
        prog.i("cutout",+m.alpha);prog.i("rooted",+b.center);
        prog.tex("surface",3,t.color);
        if(!casting) {
          prog.v2("finishRM",m.rough,m.metal);prog.f("glow",m.glow);
          prog.i("detail",+t.detail);
          prog.tex("normalMap",4,t.normal);prog.tex("orm",5,t.orm);
        }
        issue(m.id,b.rows);
        g.drawArraysInstanced(g.TRIANGLES,0,m.count,b.rows.length/8);
      }
      if(mode==="ghost"||!wood.tiles.length)return;
      const runs=treeRuns(wood.tiles,casting?l.matrix:f.matrix,f.k,maxShift);
      prog.i("natural",1);prog.i("rooted",1);
      if(!casting) {
        prog.i("detail",0);prog.f("glow",0);prog.v2("finishRM",.91,0);
      }
      for(const run of runs) {
        const leaf=["cluster","pine_far","pine","pine_close"][run.level];
        for(const key of run.level>0?[leaf,"pine_trunk"]:[leaf]) {
          const m=mesh(key);
          prog.i("cutout",+m.alpha);prog.tex("surface",3,surface(m.tag).color);
          g.bindVertexArray(m.id);
          g.bindBuffer(g.ARRAY_BUFFER,treeBuffer);
          attr(4,4,32,run.start*32);attr(5,4,32,run.start*32+16);
          g.drawArraysInstanced(g.TRIANGLES,0,m.count,run.count);
          // Restore the shared VAO's dynamic buffer for placed and ghost parts.
          instances();
        }
      }
      prog.i("natural",0);
    }
    function drawWater(f,l) {
      if(!water.length)return;
      const rows=[];
      for(const o of water) if(visible(f,o))rows.push(o.x,o.y,o.z,o.index,o.dx,o.dy,o.dz,0);
      if(!rows.length)return;
      if(!floorZ) {
        g.bindFramebuffer(FB,bottomTarget);
        bed=tex(width,heightPX);floorZ=tex(width,heightPX,null,g.NEAREST,g.DEPTH_COMPONENT24);
        g.framebufferTexture2D(FB,COLOR,T,bed,0);
        g.framebufferTexture2D(FB,g.DEPTH_ATTACHMENT,T,floorZ,0);
        g.drawBuffers([COLOR]);checkTarget();
      }
      g.bindFramebuffer(g.READ_FRAMEBUFFER,scene);g.readBuffer(COLOR);
      g.bindFramebuffer(g.DRAW_FRAMEBUFFER,bottomTarget);
      g.blitFramebuffer(0,0,width,heightPX,0,0,width,heightPX,g.COLOR_BUFFER_BIT|g.DEPTH_BUFFER_BIT,g.NEAREST);
      g.bindFramebuffer(FB,scene);
      bindField(lake,f.matrix);light(lake,f,l);lake.tex("bank",4,ground);
      lake.v3("absorption",extinction);lake.tex("bed",3,bed);lake.tex("bottomZ",5,floorZ);
      issue(waterArray,rows);
      g.drawArraysInstanced(g.TRIANGLE_STRIP,0,4,rows.length/8);
    }
    const frame=()=>cam.frame(canvas.clientWidth||1,canvas.clientHeight||1);
    let lastLight;
    function render() {
      const f=frame(),dpr=Math.min(1.25,root.devicePixelRatio||1,limit/f.width,limit/f.height);
      const w=Math.max(1,Math.round(f.width*dpr)),h=Math.max(1,Math.round(f.height*dpr));
      if(w===width&&h===height&&!dirty)return;
      resize(w,h);
      plan=detailPlan(f);
      const l=lightFrame(f,side,lo,hi);
      g.bindFramebuffer(FB,shadow);g.viewport(0,0,side,side);
      g.clear(g.DEPTH_BUFFER_BIT);
      // Apply slope bias only to the heightfield caster. Thin needles and
      // bearing feet still meet the ground at the base of each object.
      g.enable(g.POLYGON_OFFSET_FILL);g.polygonOffset(1.5,1.);
      terrainPass(f,l,true);
      g.disable(g.POLYGON_OFFSET_FILL);
      drawObjects(f,l,placed,"shadow");
      g.bindFramebuffer(FB,scene);g.viewport(0,0,w,h);
      g.clearBufferfv(g.COLOR,0,[.112,.16,.189,1]);
      g.clearBufferfv(g.COLOR,1,[1,0,1,0]);
      g.clear(g.DEPTH_BUFFER_BIT);
      terrainPass(f,l,false);drawObjects(f,l,placed,"scene");drawWater(f,l);
      lastLight=l;lastFrame=f;dirty=false;
    }
    function preview(f,c) {
      if(!c)return;
      if(c.kind==="place") {
        const model=p.models?.[c.model];
        if(!model?.items)return;
        const y=state.heightAt?.(c.x,c.z)??Math.round(sample(p,state,c.x,c.z));
        const list=objects(ghostStamp??stamp(model,c,y),shapes,templates);
        drawObjects(f,lastLight,list,"ghost");
      } else if(c.points?.length>1) {
        const path=[];
        for(let i=1;i<c.points.length;i++){
          const [x,z]=c.points[i-1],[u,w]=c.points[i];
          const n=clamp(Math.ceil(Math.hypot(x-u,z-w)/p.cell),1,128);
          for(let j=i===1?0:1;j<=n;j++){
            const a=x+(u-x)*j/n,b=z+(w-z)*j/n;
            const h=state.heightAt?.(Math.round(a),Math.round(b))??sample(p,state,a,b);
            path.push(a,h+.8,b);
          }
        }
        stroke.use();stroke.mat("clip",f.matrix);g.bindVertexArray(line);
        g.bindBuffer(g.ARRAY_BUFFER,lineBuffer);
        g.bufferData(g.ARRAY_BUFFER,new Float32Array(path),g.STREAM_DRAW);
        g.drawArrays(g.LINE_STRIP,0,path.length/3);
      }
    }
    function paint() {
      queue=0;
      if(!state||g.isContextLost())return;
      render();
      const f=lastFrame;
      g.bindFramebuffer(FB,null);g.viewport(0,0,width,heightPX);
      g.bindVertexArray(null);g.clear(g.DEPTH_BUFFER_BIT);
      present.use();present.tex("source",0,image);present.tex("depthTex",1,depth);
      present.tex("reservations",2,reservations);
      present.v4("zoneGrid",[...(p.origin??[0,0]),p.cell,+showZones]);
      const [x,z]=brush?.points?.at(-1)||[0,0];
      present.v4("brush",[x,z,brush?.radius||0,+/^(pond|river)$/.test(brush?.kind)]);
      present.v3("center",f.center);
      present.v3("across",f.right.map(v=>v*f.k*f.width));
      present.v3("up",f.up.map(v=>v*f.span));
      present.v3("ray",f.back.map(v=>v*f.range));
      g.drawArrays(g.TRIANGLES,0,3);
      preview(f,brush);
    }
    function redraw(change=true) {
      dirty=dirty||change;
      if(!queue)queue=root.requestAnimationFrame(paint);
    }
    const samplePixel=new Uint8Array(4);
    function pick(px,py) {
      if(!state||g.isContextLost()||px<0||py<0||px>=canvas.clientWidth||py>=canvas.clientHeight)return null;
      render();
      const f=lastFrame;
      const ix=clamp(Math.floor(px*width/f.width),0,width-1);
      const iy=clamp(Math.floor(py*heightPX/f.height),0,heightPX-1);
      g.bindFramebuffer(FB,scene);g.readBuffer(COLOR+1);
      g.readPixels(ix,heightPX-1-iy,1,1,g.RGBA,g.UNSIGNED_BYTE,samplePixel);
      g.readBuffer(COLOR);g.bindFramebuffer(FB,null);
      const hit=decodePixel(f,samplePixel,(ix+.5)*f.width/width,(iy+.5)*f.height/heightPX);
      if(hit?.index===65531){
        hit.ground=true;
        hit.index=editAt(state.commands,hit.x,hit.z);
      }
      else if(hit?.index===65532){
        let t=f.plane(px,py);
        for(let i=0;i<4;i++)t=f.plane(px,py,sample(p,state,t[0],t[2]));
        [hit.x,hit.y,hit.z]=t;
        hit.index=editAt(state.commands,hit.x,hit.z);
      }
      else if(hit?.index===65533)hit.index=-1;
      else if(hit&&hit.index<0)hit.index=editAt(state.commands,hit.x,hit.z);
      return hit;
    }
    function draw(s) {
      if(!s||s.heights?.length!==p.cols*p.rows||s.materials?.length!==s.heights.length)
        throw Error("Размер поля не совпадает с проектом.");
      const list=objects(s.blocks||[],shapes,templates);
      for(const o of list)if(!shapes[o.key])throw Error("Нет формы WKM3 для "+o.key);
      const ponds=(s.water||[]).map(([x,y,z,u,v,w,,,index=-1])=>({
        x:(x+u)/2,y,z:(z+w)/2,dx:u-x,dy:v-y,dz:w-z,index}));
      placed=list;water=ponds;upload(s);state=s;
      g.bindTexture(T,reservations);
      g.pixelStorei(g.UNPACK_ALIGNMENT,1);
      g.texSubImage2D(T,0,0,0,p.cols,p.rows,g.RED,g.UNSIGNED_BYTE,s.protected);
      g.pixelStorei(g.UNPACK_ALIGNMENT,4);
      updateStamp(brush);
      candidates=refinement(p,s);
      cache.clear();
      if(candidates.length){lo-=128;hi+=128;}
      redraw();
    }
    function updateStamp(c) {
      ghostStamp=null;
      siteError="";
      if(c?.kind==="place"&&state?.previewSite) {
        try{ghostStamp=state.previewSite(c);}
        catch(error){siteError=error.message;}
      }
    }
    const observer=root.ResizeObserver?new root.ResizeObserver(()=>redraw()):null;
    observer?.observe(canvas);
    return {
      draw,pick,
      dragOffset(a,b) {
        const f=frame(), start=f.plane(...a), end=f.plane(...b);
        return [Math.round(end[0]-start[0]),Math.round(end[2]-start[2])];
      },
      protectedAreas(v){showZones=!!v;redraw(false);},
      cursor(c){brush=c;updateStamp(c);redraw(false);return siteError;},
      pan(dx,dy){cam.pan(dx,dy,frame());redraw();},
      orbit(dx,dy){cam.orbit(dx,dy);redraw();},
      zoom(delta,x,y){
        const f=frame();
        const hit=dirty?null:pick(x,y);
        cam.zoom(delta,x,y,f,hit&&[hit.x,hit.y,hit.z]);redraw();
      },
      showGroup(bounds){cam.showGroup(bounds,canvas.clientWidth/Math.max(1,canvas.clientHeight));redraw();},
      home(){cam.home();redraw();},top(){cam.top();redraw();},
      scale(){return frame().k*10;},
      destroy(){
        observer?.disconnect();
        if(queue)root.cancelAnimationFrame(queue);
        textures.forEach(x=>g.deleteTexture(x));
        arrays.forEach(x=>g.deleteVertexArray(x));buffers.forEach(x=>g.deleteBuffer(x));
        fbos.forEach(x=>g.deleteFramebuffer(x));programs.forEach(x=>g.deleteProgram(x.id));
        state=null;
      }
    };
  }
  function decodePixel(f,rgba,x,y) {
    const code=rgba[0]+256*rgba[2];
    if(code===65535)return null;
    const [a,b,c]=f.point(x,y,code/65535);
    return {x:a,y:b,z:c,index:rgba[1]+256*rgba[3]-1};
  }
  function editAt(commands,x,z) {
    if(!commands)return -1;
    for(let i=commands.length-1;i>=0;i--) {
      const c=commands[i];
      if(!c.points?.length||c.kind==="forest")continue;
      const rr=c.radius*c.radius;
      let [a,b]=c.points[0];
      for(const [u,v] of c.points) {
        const dx=u-a,dz=v-b;
        const t=clamp(((x-a)*dx+(z-b)*dz)/(dx*dx+dz*dz||1),0,1);
        if((x-a-t*dx)**2+(z-b-t*dz)**2<=rr)return i;
        a=u;b=v;
      }
    }
    return -1;
  }
  root.StudioWorldView={create,sample};
  if(typeof module==="object"&&module.exports)
    module.exports={camera,lightFrame,windowTiles,sample,stamp,cut,pose,objects,treeKey,meshData,decodePixel,
      editAt,forestBatch,treeRuns,cluster,roadField,sun,shoreField,colors,extinction,
      refinement,chooseDetail,neighbours,heightsPage,tilesForPass,shoreDetail,sampleLimit};
})(typeof window==="object"?window:globalThis);

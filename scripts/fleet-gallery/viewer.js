"use strict";

const $ = id => document.getElementById(id);
const catalogue = JSON.parse($("assets").textContent);
$("assets").remove();
const canvas = $("canvas");
const roles = ["#7b9fb4", "#ffd379", "#69e9ae", "#ff7352", "#ac99ef"];
const neutral = ["22556e","30343a","e0ebf0","1a1b1e","ffd534","85888e","15e0b3",
                 "e0ceba","ff710e","d7642b","114e6a","39d1fc","c4cbd0","495965","8797c9"];
const hex = s => s.replace("#","").match(/../g).map(channel => parseInt(channel,16)/255);
const clamp = (x, lo, hi) => Math.min(hi, Math.max(x,lo));
const neg = a => a.map(x => -x);
const scale = (a,v) => a.map(x => v*x);
const add = (a,b) => a.map((x,i) => x+b[i]);
const lengthOf = a => Math.hypot(...a);
const unit = a => scale(a,1/Math.max(1e-8,lengthOf(a)));
const dot = (a,b) => a.reduce((s,v,i) => s+v*b[i],0);
const cross = (a,b) => a.map((_,i) => a[(i+1)%3]*b[(i+2)%3]-a[(i+2)%3]*b[(i+1)%3]);
const project = (matrix,p) => [0,1,2].map(a=>matrix[12+a]+matrix[a]*p[0]+matrix[4+a]*p[1]+matrix[8+a]*p[2]);
const number = n => n.toLocaleString("ru-RU", {maximumFractionDigits:1});
const matrix = (axes, origin) => axes.flatMap(a=>[...a,0]).concat(origin,1);
const identity = (origin=[0,0,0]) => matrix([[1,0,0],[0,1,0],[0,0,1]],origin);

async function unpack(code) {
  const b = Uint8Array.from(atob(code),c=>c.charCodeAt(0));
  const stream = new Blob([b]).stream().pipeThrough(new DecompressionStream("deflate"));
  return new Uint8Array(await new Response(stream).arrayBuffer());
}

function bounds() {
  const lo = Array(3).fill(Infinity), hi = neg(lo);
  return {
    lo, hi,
    add(p) {
      for (let i=0;i<3;i++) {
        lo[i]=Math.min(lo[i],p[i]);
        hi[i]=Math.max(hi[i],p[i]);
      }
    },
    middle:()=>scale(add(lo,hi),.5),
    size:()=>add(hi,neg(lo))
  };
}

// Joint ownership is measured by fleet_part_contacts.py. Classify complete GLB
// solids against the bearing plane, never triangle centroids or voxel tags.
function byJoint(entry, extras, positions, indices, ends, id, totals) {
  if(!entry.joints.length)return [{indices,owner:id}];
  const upper=entry.joints.length, height=extras.studio.bearing_mm/1000;
  if(id!==0){
    totals[id]+=ends.length;
    return [{indices,owner:id}];
  }
  const spans=new Map();
  let start=0;
  for(const end of ends){
    let lo=Infinity,hi=-Infinity;
    for(let i=start;i<end;i++){
      const y=positions[indices[i]*3+1];
      lo=Math.min(lo,y);hi=Math.max(hi,y);
    }
    if(lo+1e-6<height && hi-1e-6>height)throw Error("Деталь пересекает ось поворота");
    const owner=lo>=height-1e-6?upper:0;
    totals[owner]++;
    if(!spans.has(owner))spans.set(owner,[]);
    const parts=spans.get(owner);
    for(let i=start;i<end;i++)parts.push(indices[i]);
    start=end;
  }
  return Array.from(spans,([owner,values])=>({owner,indices:new indices.constructor(values)}));
}

function interfaces(entry, nodes, totals, radius) {
  return entry.joints.map(item=>{
    const child=item.link[1];
    if(item.detached.reduce((n,id)=>n+totals[id],0)!==item.solids)
      throw Error("Состав узла не соответствует модели");
    let title, direction;
    if(child===nodes.length){
      title="Поворотный верх";
      direction=[0,1,0];
    }else if(entry.kind==="Meridian"){
      title=["Заднее левое колесо","Переднее левое колесо",
             "Заднее правое колесо","Переднее правое колесо"][child-1];
      direction=[0,0,Math.sign(nodes[child].centre[2])];
    }else if(entry.kind==="Fumarole"){
      title="Задний корпус";
      direction=[-1,0,0];
    }else{
      const joints=["основание","колено","стопа"];
      title="Нога "+Math.ceil(child/3)+" · "+joints[(child-1)%3];
      const [x,,z]=nodes[child].centre;
      direction=unit([x,-.55,z]);
    }
    return {...item,title,direction,offset:scale(direction,radius*.65)};
  });
}

const FOUNDRY_NODE = /^F(\d{2,})_(.+)$/;

// Read the validated, embedded Studio or Foundry subset. No network or local file access.
function decode(entry, raw, grid) {
  const span = new DataView(raw.buffer, raw.byteOffset, raw.byteLength).getUint32(12,true);
  const doc = JSON.parse(new TextDecoder().decode(raw.subarray(20,20+span)));
  const extra = doc.asset.extras || {};
  const regFrames = extra.registration?.frames || null;
  const read = index => {
    const a=doc.accessors[index], view=doc.bufferViews[a.bufferView];
    const start=raw.byteOffset+28+span+(view.byteOffset || 0)+(a.byteOffset || 0);
    if(a.componentType===5126) return new Float32Array(raw.buffer,start,a.count*3);
    const Type=a.componentType===5123 ? Uint16Array : Uint32Array;
    return new Type(raw.buffer,start,a.count);
  };
  const root=entry.frames[0], pitch=root.mm/1000;
  let offset=0;
  const frames=entry.frames.map(frame=>{
    const n=frame.size.reduce((a,b)=>a*b);
    const pos=scale(frame.origin,pitch), axes=frame.axes.map(v=>scale(v,pitch));
    const paint=grid.subarray(offset,offset+n);
    const tags=grid.subarray(offset+grid.length/2,offset+n+grid.length/2);
    offset+=n;
    return {size:frame.size, transform:matrix(axes,pos), paint, tags};
  });
  const frameBaseGid=[];
  if(entry.foundry && entry.frameNames) {
    let acc=0;
    for(const list of entry.frameNames) {
      frameBaseGid.push(acc);
      acc+=list.length;
    }
  }
  const box=bounds();
  const totals=Array(entry.joints.length+1).fill(0);
  const nodes=doc.scenes[doc.scene || 0].nodes.map((id,groupIndex)=>{
    const node=doc.nodes[id], local=bounds();
    const name=node.name || "";
    const regMat=name && regFrames ? regFrames[name] : null;
    const transform=node.matrix || regMat || identity(scale(root.origin,pitch));
    let frameIndex=0, memberName=name, localIndex=groupIndex, gid=groupIndex;
    if(entry.foundry) {
      const m=FOUNDRY_NODE.exec(name);
      if(!m) throw Error("Некорректное имя узла GLB "+name);
      frameIndex=Number(m[1]);
      memberName=m[2];
      if(frameIndex<0 || frameIndex>=frames.length) throw Error("Кадр вне диапазона "+name);
      const localList=entry.frameNames?.[frameIndex];
      localIndex=localList ? localList.indexOf(memberName) : 0;
      if(localIndex<0) throw Error("Узел отсутствует в описании кадра "+name);
      gid=(frameBaseGid[frameIndex] || 0)+localIndex;
    }
    const surfaces=doc.meshes[node.mesh].primitives.flatMap(p=>{
      const mat=doc.materials[p.material];
      const pos=read(p.attributes.POSITION);
      for(let i=0;i<pos.length;i+=3) {
        const world=project(transform,pos.subarray(i,i+3));
        local.add(world);
        box.add(world);
      }
      const indices=read(p.indices), ends=p.extras?.ends||[indices.length];
      return byJoint(entry,extra,pos,indices,ends,id,totals).map(part=>({
        pos,normal:read(p.attributes.NORMAL),...part,slot:mat.extras.finish,
        rough:mat.pbrMetallicRoughness.roughnessFactor
      }));
    });
    return {
      groupIndex, name, frameIndex, memberName, localIndex, gid,
      transform, surfaces, centre:local.middle(),
      fallbackColor:Assembly.colorForIndex(gid)
    };
  });
  const mid=box.middle(), extent=box.size(), radius=lengthOf(extent)/2;
  for(const node of nodes) {
    const delta=add(node.centre,neg(mid));
    node.offset=lengthOf(delta)<.07*radius ? [0,0,0] : scale(unit(delta),radius*.47);
  }
  const joints=interfaces(entry,nodes,totals,radius);
  return {entry, frames, nodes, box, mid, radius, extent, joints,
          base:(extra.paint||neutral).map(hex), strengths:extra.studio?.team_paint || []};
}

// One quad per exposed physical face. Rebuild only on cut changes. Slice by
// transformed cell centre, keeping independent local frames on moving parts.
function sides(frame, axis, limit) {
  const [nx,ny,nz]=frame.size;
  const m=frame.transform, stride=nx*ny;
  const {paint,tags}=frame;
  let mask=paint;
  if (Number.isFinite(limit)) {
    mask=paint.slice();
    const dx=m[axis], dy=m[axis+4], dz=m[axis+8];
    const d0=m[axis+12]+.5*(dx+dy+dz)-limit;
    for(let z=0,i=0;z<nz;z++)for(let y=0;y<ny;y++){
      const d=d0+dy*y+dz*z;
      for(let x=0;x<nx;x++,i++) if(d+dx*x>0)mask[i]=0;
    }
  }
  let data=new Uint8Array(24576), n=0;
  function face(i,x,y,z,dir,other) {
    if(n===data.length) {
      const more=new Uint8Array(2*n);
      more.set(data);
      data=more;
    }
    data[n++]=x;data[n++]=y;data[n++]=z;data[n++]=paint[i];
    data[n++]=dir;data[n++]=tags[i]+(other>=0 && paint[other]?8:0);
  }
  for(let z=0,i=0;z<nz;z++)for(let y=0;y<ny;y++)for(let x=0;x<nx;x++,i++) {
    if(!mask[i]) continue;
    if(!x || !mask[i-1]) face(i,x,y,z,0,x?i-1:-1);
    if(x===nx-1 || !mask[i+1]) face(i,x,y,z,1,x===nx-1?-1:i+1);
    if(!y || !mask[i-nx]) face(i,x,y,z,2,y?i-nx:-1);
    if(y===ny-1 || !mask[i+nx]) face(i,x,y,z,3,y===ny-1?-1:i+nx);
    if(!z || !mask[i-stride]) face(i,x,y,z,4,z?i-stride:-1);
    if(z===nz-1 || !mask[i+stride]) face(i,x,y,z,5,z===nz-1?-1:i+stride);
  }
  return data.subarray(0,n);
}

function palette(asset, team) {
  const tint=team==="red"?[.53,.17,.12]:[.14,.33,.46];
  const pigment=tint.map(c=>c/Math.max(...tint)).map(v=>.5*v*(1+v));
  const out=[];
  for(let i=0;i<15;i++) {
    const src=asset.base[i] || hex(neutral[i]);
    const colour=i?src:tint;
    const value=Math.max(.58,...colour);
    const strength=(asset.strengths[i] || 0)/255;
    const rgb=colour.map((c,j)=>c+(value*pigment[j]-c)*strength);
    out.push(...rgb,[5,7,12].includes(i+1)?1:0);
  }
  return out;
}

function ortho(dir, right, center, width, height, far, vertical=0) {
  const a=scale(right,1/width), b=scale(cross(dir,right),1/height), c=scale(dir,-1/far);
  return [a[0],b[0],c[0],0,a[1],b[1],c[1],0,a[2],b[2],c[2],0,
          -dot(a,center),vertical-dot(b,center),-dot(c,center),1];
}

const vertexSource=`#version 300 es
precision highp float;
layout(location=0) in vec3 point;
layout(location=1) in vec3 normal;
layout(location=2) in vec4 cell;
layout(location=3) in vec2 side;
uniform mat4 frame;
uniform mat4 view;
uniform mat4 lightSpace;
uniform int mesh;
uniform vec3 move;
uniform vec3 moveB;
uniform vec4 colours[15];
uniform vec3 roles[5];
uniform vec4 memberTint;
uniform int slot;
uniform bool systems;
out vec3 world;
out vec3 n;
out vec3 shadowPt;
out vec2 uv;
out vec4 pigment;
void main(){
  vec3 p=point;
  vec3 norm=normal;
  uv=vec2(0.5);
  pigment=colours[slot];
  if(mesh==1 || mesh==3) {
    int face=int(side.x);
    int d=face/2;
    uv=vec2(gl_VertexID%2, gl_VertexID/2);
    p=cell.xyz;
    p[d]+=float(face%2);
    p[(d+1)%3]+=uv.x;
    p[(d+2)%3]+=uv.y;
    norm=vec3(0.);
    norm[d]=float(face%2)*2.-1.;
    if(mesh==1) {
      int code=int(side.y);
      int role=code%8-1;
      pigment=colours[int(cell.w)-1];
      if(systems) pigment=vec4(roles[role],role>0?.36:0.);
      else if(code>=8) pigment.rgb=mix(pigment.rgb,vec3(.90,.70,.38),.44);
    } else {
      pigment=memberTint;
      if(int(side.y)>=4) pigment.rgb*=0.90;
    }
  } else if(mesh==4 || mesh==5 || mesh==6) {
    pigment=memberTint;
  }
  if(mesh==5) {
    world=p+mix(move,moveB,normal.x);
    n=vec3(0.,1.,0.);
  } else {
    world=(frame*vec4(p,1.)).xyz+move;
    n=mat3(frame)*norm;
  }
  shadowPt=(lightSpace*vec4(world,1.)).xyz*.5+.5;
  gl_Position=view*vec4(world,1.);
}`;

const fragmentSource=`#version 300 es
precision highp float;
precision highp int;
uniform int mesh;
uniform vec3 lamp;
uniform vec3 eye;
uniform float rough;
uniform float alphaScale;
uniform sampler2D shadows;
in vec3 world;
in vec3 n;
in vec3 shadowPt;
in vec2 uv;
in vec4 pigment;
out vec4 outPixel;
float shadow(float angle) {
  if(any(lessThan(shadowPt,vec3(0.)))||any(greaterThan(shadowPt,vec3(1.))))return 0.;
  float s=0.;
  vec2 stepSize=1./vec2(textureSize(shadows,0));
  for(int i=-1;i<=1;i++)for(int j=-1;j<=1;j++){
    float stored=texture(shadows,shadowPt.xy+vec2(float(i),float(j))*stepSize).r;
    s+=step(stored+.00026+.00084*(1.-angle),shadowPt.z);
  }
  return s/9.;
}
void main() {
  if(mesh==5) {
    outPixel=vec4(pigment.rgb,alphaScale);
    return;
  }
  vec3 N=normalize(n);
  float NoL=max(dot(lamp,N),0.);
  float occlusion=shadow(NoL);
  if(mesh==2) {
    outPixel=vec4(.02,.05,.08,.51*occlusion);
    return;
  }
  if(mesh==4) {
    float shade=.72+.28*NoL;
    vec3 col=clamp(pigment.rgb*shade+pigment.a*pigment.rgb*.45,0.,1.);
    outPixel=vec4(col,alphaScale);
    return;
  }
  float lit=(1.-occlusion*.87);
  float edge=pow(1.-clamp(abs(dot(N,eye)),0.,1.),3.);
  vec3 bounce=vec3(.31,.38,.48)+N.y*vec3(.16,.18,.20);
  float shade=.68*max(dot(normalize(vec3(-.6,.6,.7)),N),0.);
  vec3 diffuse=bounce+lit*(NoL*vec3(.97,.91,.85))+shade*vec3(.34,.48,.66);
  float spec=pow(max(0.,dot(N,normalize(eye+lamp))),mix(95.,11.,rough));
  vec3 base=pow(pigment.rgb,vec3(2.2));
  vec3 light=base*diffuse+spec*lit*(1.-.84*rough)*.36+edge*vec3(.035,.06,.085);
  light+=pigment.a*(base*1.35+.10*pigment.rgb);
  if(mesh==1 || mesh==3) {
    vec2 grid=abs(uv-.5);
    float line=max(grid.x,grid.y);
    float px=max(fwidth(uv.x),fwidth(uv.y));
    light*=1.-.34*(1.-smoothstep(.15,.55,px))*smoothstep(.5-max(.017,.84*px),.5,line);
  }
  outPixel=vec4(pow(clamp(light,0.,1.),vec3(1./2.2)),1.);
}`;


function createRenderer(canvas) {
  const gl=canvas.getContext("webgl2",{antialias:true,alpha:true,premultipliedAlpha:false});
  if(!gl) throw Error("Нужна поддержка WebGL 2. Модели также можно открыть в самой игре через папку Gallery.");
  const makeProgram=source=>{
    const prog=gl.createProgram();
    for(const [type,body] of [[gl.VERTEX_SHADER,vertexSource],[gl.FRAGMENT_SHADER,source]]) {
      const shader=gl.createShader(type);
      gl.shaderSource(shader,body);
      gl.compileShader(shader);
      if(!gl.getShaderParameter(shader,gl.COMPILE_STATUS))throw Error(gl.getShaderInfoLog(shader));
      gl.attachShader(prog,shader);
      gl.deleteShader(shader);
    }
    gl.linkProgram(prog);
    if(!gl.getProgramParameter(prog,gl.LINK_STATUS))throw Error(gl.getProgramInfoLog(prog));
    const loc={};
    for (const key of ["view","lightSpace","frame","mesh","move","moveB","colours","roles",
                       "memberTint","systems","slot","lamp","eye","rough","alphaScale","shadows"]) {
      loc[key]=gl.getUniformLocation(prog,key);
    }
    return {prog,loc};
  };
  const display=makeProgram(fragmentSource);
  const depth=makeProgram("#version 300 es\nprecision highp float;void main(){}");
  const lamp=unit([.35,1.08,-.64]);
  const depthMap=gl.createTexture(), buffer=gl.createFramebuffer();
  const edge=1536;
  gl.bindTexture(gl.TEXTURE_2D,depthMap);
  gl.texImage2D(gl.TEXTURE_2D,0,gl.DEPTH_COMPONENT24,edge,edge,0,gl.DEPTH_COMPONENT,gl.UNSIGNED_INT,null);
  for(const param of [gl.TEXTURE_MAG_FILTER,gl.TEXTURE_MIN_FILTER])gl.texParameteri(gl.TEXTURE_2D,param,gl.NEAREST);
  for(const param of [gl.TEXTURE_WRAP_S,gl.TEXTURE_WRAP_T])gl.texParameteri(gl.TEXTURE_2D,param,gl.CLAMP_TO_EDGE);
  gl.bindFramebuffer(gl.FRAMEBUFFER,buffer);
  gl.framebufferTexture2D(gl.FRAMEBUFFER,gl.DEPTH_ATTACHMENT,gl.TEXTURE_2D,depthMap,0);
  gl.drawBuffers([gl.NONE]);
  gl.readBuffer(gl.NONE);
  if(gl.checkFramebufferStatus(gl.FRAMEBUFFER)!==gl.FRAMEBUFFER_COMPLETE) throw Error("Недоступна карта теней");
  gl.bindFramebuffer(gl.FRAMEBUFFER,null);
  gl.enable(gl.DEPTH_TEST);
  gl.depthFunc(gl.LEQUAL);

  function batch(data,instanced=false) {
    const vao=gl.createVertexArray(), buffers=[];
    gl.bindVertexArray(vao);
    function upload(type,values) {
      const b=gl.createBuffer();
      buffers.push(b);
      gl.bindBuffer(type,b);
      gl.bufferData(type,values,gl.STATIC_DRAW);
    }
    if(instanced){
      upload(gl.ARRAY_BUFFER,data);
      for(const [loc,size,offset] of [[2,4,0],[3,2,4]]) {
        gl.enableVertexAttribArray(loc);
        gl.vertexAttribPointer(loc,size,gl.UNSIGNED_BYTE,false,6,offset);
        gl.vertexAttribDivisor(loc,1);
      }
    } else {
      for(const [loc,values] of [[0,data.pos],[1,data.normal]]) {
        upload(gl.ARRAY_BUFFER,values);
        gl.enableVertexAttribArray(loc);
        gl.vertexAttribPointer(loc,3,gl.FLOAT,false,0,0);
      }
      upload(gl.ELEMENT_ARRAY_BUFFER,data.indices);
    }
    gl.bindVertexArray(null);
    gl.bindBuffer(gl.ARRAY_BUFFER,null);
    const count=instanced?data.length/6:data.indices.length;
    const type=!instanced && data.indices instanceof Uint16Array?gl.UNSIGNED_SHORT:gl.UNSIGNED_INT;
    return {
      draw(){
        gl.bindVertexArray(vao);
        if(instanced)gl.drawArraysInstanced(gl.TRIANGLE_STRIP,0,4,count);
        else gl.drawElements(gl.TRIANGLES,count,type,0);
      },
      remove(){
        gl.deleteVertexArray(vao);
        buffers.forEach(b=>gl.deleteBuffer(b));
      }
    };
  }
  function batchAssemblyFaces(data,count) {
    const vao=gl.createVertexArray(), buf=gl.createBuffer();
    gl.bindVertexArray(vao);
    gl.bindBuffer(gl.ARRAY_BUFFER,buf);
    gl.bufferData(gl.ARRAY_BUFFER,data,gl.STATIC_DRAW);
    gl.enableVertexAttribArray(2);
    gl.vertexAttribPointer(2,3,gl.UNSIGNED_SHORT,false,8,0);
    gl.vertexAttribDivisor(2,1);
    gl.enableVertexAttribArray(3);
    gl.vertexAttribPointer(3,2,gl.UNSIGNED_BYTE,false,8,6);
    gl.vertexAttribDivisor(3,1);
    gl.bindVertexArray(null);
    gl.bindBuffer(gl.ARRAY_BUFFER,null);
    return {
      draw(){
        gl.bindVertexArray(vao);
        gl.drawArraysInstanced(gl.TRIANGLE_STRIP,0,4,count);
      },
      remove(){
        gl.deleteVertexArray(vao);
        gl.deleteBuffer(buf);
      }
    };
  }
  function batchLines(lines) {
    const vao=gl.createVertexArray(), buffers=[];
    gl.bindVertexArray(vao);
    for(const [loc,values] of [[0,lines.pos],[1,lines.side]]) {
      const b=gl.createBuffer();
      buffers.push(b);
      gl.bindBuffer(gl.ARRAY_BUFFER,b);
      gl.bufferData(gl.ARRAY_BUFFER,values,gl.STATIC_DRAW);
      gl.enableVertexAttribArray(loc);
      gl.vertexAttribPointer(loc,3,gl.FLOAT,false,0,0);
    }
    gl.bindVertexArray(null);
    gl.bindBuffer(gl.ARRAY_BUFFER,null);
    const count=lines.pos.length/3;
    return {
      draw(){
        gl.bindVertexArray(vao);
        gl.drawArrays(gl.LINES,0,count);
      },
      remove(){
        gl.deleteVertexArray(vao);
        buffers.forEach(b=>gl.deleteBuffer(b));
      }
    };
  }
  const ground=batch({
    pos:new Float32Array([-1,0,-1,-1,0,1,1,0,1,1,0,-1]),
    normal:new Float32Array([0,1,0,0,1,0,0,1,0,0,1,0]),
    indices:new Uint16Array([0,1,2,2,3,0])
  });
  let shapes=[], cells=[], attFaces=[], attGpu=[], key="", object=null, shadowKey="";
  function clearAssemblyGpu() {
    for(const g of attGpu) g.remove();
    attGpu=[];
    attFaces=[];
  }
  function installAssembly(att) {
    clearAssemblyGpu();
    if(!att) return;
    const meshCache=new Map();
    const uploadMesh=m=>{
      if(!m) return null;
      if(!meshCache.has(m)) {
        const g=batch(m);
        attGpu.push(g);
        meshCache.set(m,g);
      }
      return meshCache.get(m);
    };
    const lineCache=new Map();
    const uploadLine=l=>{
      if(!l) return null;
      if(!lineCache.has(l)) {
        const g=batchLines(l);
        attGpu.push(g);
        lineCache.set(l,g);
      }
      return lineCache.get(l);
    };
    for(const m of att.members) {
      if(m.faceCount) {
        const gpu=batchAssemblyFaces(m.faces,m.faceCount);
        attGpu.push(gpu);
        attFaces.push({gid:m.gid,gpu});
      }
      for(const c of m.contacts) {
        c.selfGpu=uploadMesh(c.selfMesh);
        c.otherGpu=uploadMesh(c.otherMesh);
        c.lineGpu=uploadLine(c.lines);
      }
    }
    shadowKey="";
  }
  function install(asset) {
    gl.bindVertexArray(null);
    for(const item of [...shapes,...cells])item.gpu.remove();
    clearAssemblyGpu();
    shapes=[];cells=[];key="";shadowKey="";object=asset;
    for(const node of asset.nodes)for(const item of node.surfaces) {
      shapes.push({
        gpu:batch(item),
        slot:item.slot-1,
        rough:item.rough,
        transform:node.transform,
        offset:node.offset,
        owner:item.owner,
        gid:node.gid,
        fallbackRgb:node.fallbackColor.rgb
      });
    }
  }
  function viewHeightFor(o, w, h, split, zoom) {
    const r=o.radius*(1+.37*split);
    return {r, height:r*Math.max(1.13,1.17*h/w)/zoom};
  }
  function draw(state) {
    const {mode,team,yaw,pitch,zoom,spread,cut,axis}=state;
    const o=object;
    if(!o || !canvas.clientWidth || !canvas.clientHeight)return;
    const dpr=Math.min(window.devicePixelRatio || 1,2,2400/canvas.clientWidth);
    const w=Math.round(canvas.clientWidth*dpr), h=Math.round(canvas.clientHeight*dpr);
    if(canvas.width!==w || canvas.height!==h){canvas.width=w;canvas.height=h}
    const isJoints=mode==="joints";
    if(isJoints && !o.assembly)return;
    const model=mode==="model";
    const att=o.assembly || null;
    const foundryPartsInModel=model && o.entry.foundry && state.parts;
    const useGlbInJoints=isJoints && o.entry.foundry && state.parts;
    const split=model?spread/100:isJoints?state.detach/100:0;
    const nextKey=axis+"/"+cut;
    if(!model && !isJoints && nextKey!==key) {
      cells.forEach(({gpu})=>gpu.remove());
      cells=[];
      const limit=cut===100?Infinity:o.box.lo[axis]+o.extent[axis]*cut*.01;
      for(const frame of o.frames){
        const faces=sides(frame,axis,limit);
        if(faces.length)cells.push({transform:frame.transform,gpu:batch(faces,true)});
      }
      key=nextKey;
    }
    const inspectMode=isJoints || foundryPartsInModel;
    const selMember=inspectMode && att && state.member>=0?att.members[state.member]:null;
    const iso=Boolean(selMember && state.isolate);
    const parts=model?shapes:cells;
    const joint=model?o.joints[state.joint]:null;
    const dir=[Math.cos(yaw)*Math.cos(pitch),Math.sin(pitch),Math.sin(yaw)*Math.cos(pitch)];
    const right=[Math.sin(yaw),0,-Math.cos(yaw)];
    const {r, height}=viewHeightFor(o,w,h,split,zoom);
    const focusMid=joint
      ? add(o.mid,scale(joint.offset,split*.5))
      : selMember
        ? add(o.mid,scale(selMember.detachOffset,split*.5))
        : o.mid;
    const mid=add(focusMid,state.pan);
    const view=ortho(dir,right,mid,height*w/h,height,r*4,h<400?-.08:-.045);
    const light=ortho(lamp,unit(cross([0,1,0],lamp)),focusMid,r*1.35,r*1.35,r*3);
    const stamp=model
      ? "mesh/"+spread+"/"+state.joint+"/"+(foundryPartsInModel?"p/"+state.member+"/"+(iso?1:0):"s")
      : isJoints
        ? "att/"+(useGlbInJoints?"g":"v")+"/"+state.detach+"/"+state.member+"/"+(iso?1:0)
        : "grid/"+key;
    const directNeighbors=selMember?new Set(selMember.contacts.map(c=>c.otherGid)):null;
    const focusedContact=selMember && state.contact>=0?selMember.contacts[state.contact]:null;
    const moveFor=m=>{
      if(!selMember) return scale(m.explodeOffset,split);
      return m.gid===selMember.gid ? scale(selMember.detachOffset,split) : [0,0,0];
    };
    const tintForGid=(gid, fallbackRgb)=>{
      const rgb=att && att.members[gid] ? att.members[gid].rgb : fallbackRgb;
      if(!selMember) return [...rgb,0];
      if(gid===selMember.gid) return [...rgb,.06];
      if(focusedContact && gid===focusedContact.otherGid) return [.19,.27,.35,0];
      if(directNeighbors && directNeighbors.has(gid)) return [.13,.19,.26,0];
      return [.08,.12,.16,0];
    };
    for(const pass of [depth,display]) {
      const {prog,loc}=pass;
      const isDepth=pass===depth;
      if(isDepth && shadowKey===stamp)continue;
      gl.useProgram(prog);
      gl.bindTexture(gl.TEXTURE_2D,isDepth?null:depthMap);
      gl.bindFramebuffer(gl.FRAMEBUFFER,isDepth?buffer:null);
      gl.viewport(0,0,isDepth?edge:w,isDepth?edge:h);
      gl.clear(gl.COLOR_BUFFER_BIT|gl.DEPTH_BUFFER_BIT);
      gl.uniformMatrix4fv(loc.view,false,isDepth?light:view);
      gl.uniformMatrix4fv(loc.lightSpace,false,light);
      gl.uniform3fv(loc.eye,dir);
      gl.uniform3fv(loc.lamp,lamp);
      gl.uniform1i(loc.shadows,0);
      gl.uniform4fv(loc.colours,palette(o,team));
      gl.uniform3fv(loc.roles,roles.flatMap(hex));
      gl.uniform1i(loc.systems,mode==="roles"?1:0);
      gl.uniform1i(loc.slot,0);
      gl.uniform1f(loc.rough,isJoints?.58:.62);
      gl.uniform1f(loc.alphaScale,1.);
      gl.uniform3f(loc.move,0,0,0);
      gl.uniform3f(loc.moveB,0,0,0);
      if(isJoints && !useGlbInJoints) {
        gl.uniform1i(loc.mesh,3);
        for(const item of attFaces) {
          const m=att.members[item.gid];
          if(iso && m.gid!==selMember.gid) continue;
          gl.uniformMatrix4fv(loc.frame,false,m.transform);
          gl.uniform3fv(loc.move,moveFor(m));
          gl.uniform4fv(loc.memberTint,tintForGid(m.gid,m.rgb));
          item.gpu.draw();
        }
      } else if(useGlbInJoints || foundryPartsInModel) {
        gl.uniform1i(loc.mesh,6);
        for(const item of shapes) {
          if(iso && item.gid!==selMember.gid) continue;
          const m=att ? att.members[item.gid] : null;
          gl.uniformMatrix4fv(loc.frame,false,item.transform);
          gl.uniform3fv(loc.move,m ? moveFor(m) : scale(item.offset,split));
          gl.uniform1f(loc.rough,item.rough);
          gl.uniform4fv(loc.memberTint,tintForGid(item.gid,item.fallbackRgb));
          item.gpu.draw();
        }
      } else {
        gl.uniform1i(loc.mesh,model?0:1);
        for(const item of parts) {
          gl.uniformMatrix4fv(loc.frame,false,item.transform);
          if(model) {
            const shift=joint ? (joint.detached.includes(item.owner)?joint.offset:[0,0,0]) : item.offset;
            gl.uniform3fv(loc.move,scale(shift,split));
            gl.uniform1i(loc.slot,item.slot);
            gl.uniform1f(loc.rough,item.rough);
          }
          item.gpu.draw();
        }
      }
      if(!isDepth && dir[1]>.05 && split===0 && !iso) {
        const floor=identity([o.mid[0],o.box.lo[1]-.008*r,o.mid[2]]);
        floor[0]=floor[10]=r*3.4;
        gl.uniformMatrix4fv(loc.frame,false,floor);
        gl.uniform3f(loc.move,0,0,0);
        gl.uniform1i(loc.mesh,2);
        ground.draw();
      }
      const drawOverlay=!isDepth && state.pins && att && (isJoints || (foundryPartsInModel && selMember));
      if(drawOverlay) {
        const contactsToDraw=[];
        if(selMember) {
          selMember.contacts.forEach((c,ci)=>contactsToDraw.push({
            c,
            active:!focusedContact || state.contact===ci,
            moveSelf:moveFor(selMember),
            moveOther:moveFor(att.members[c.otherGid]),
            drawOther:!iso
          }));
        } else {
          for(const m of att.members) {
            for(const c of m.contacts) {
              if(c.role!=="parent") continue;
              contactsToDraw.push({
                c,
                active:true,
                moveSelf:moveFor(att.members[c.selfGid]),
                moveOther:moveFor(att.members[c.otherGid]),
                drawOther:true
              });
            }
          }
        }
        if(contactsToDraw.length) {
          const drawStuds=(xray)=>{
            gl.uniform1i(loc.mesh,4);
            for(const entry of contactsToDraw) {
              const {c,active,moveSelf,moveOther,drawOther}=entry;
              const rgb=c.kind==="socket"?[.32,.94,1.]:[1.,.75,.26];
              const glow=selMember ? (active?.78:.15) : .62;
              const dim=active?1:.55;
              gl.uniform4fv(loc.memberTint,[rgb[0]*dim,rgb[1]*dim,rgb[2]*dim,glow]);
              gl.uniform1f(loc.alphaScale,xray?(active?.46:.16):1.);
              if(c.selfGpu) {
                gl.uniformMatrix4fv(loc.frame,false,c.selfTransform);
                gl.uniform3fv(loc.move,moveSelf);
                c.selfGpu.draw();
              }
              if(drawOther && c.otherGpu) {
                gl.uniformMatrix4fv(loc.frame,false,c.otherTransform);
                gl.uniform3fv(loc.move,moveOther);
                c.otherGpu.draw();
              }
            }
          };
          drawStuds(false);
          if(state.xray) {
            gl.enable(gl.BLEND);
            gl.blendFuncSeparate(gl.SRC_ALPHA,gl.ONE_MINUS_SRC_ALPHA,gl.ZERO,gl.ONE);
            gl.depthFunc(gl.GREATER);
            gl.depthMask(false);
            drawStuds(true);
            gl.depthFunc(gl.LEQUAL);
            gl.depthMask(true);
            gl.disable(gl.BLEND);
          }
          if(!iso) {
            gl.enable(gl.BLEND);
            gl.blendFunc(gl.SRC_ALPHA,gl.ONE_MINUS_SRC_ALPHA);
            gl.depthMask(false);
            gl.uniform1i(loc.mesh,5);
            for(const entry of contactsToDraw) {
              const {c,active,moveSelf,moveOther}=entry;
              if(!c.lineGpu || (split===0 && c.kind!=="socket")) continue;
              const rgb=c.kind==="socket"?[.35,.94,1.]:[1.,.77,.30];
              gl.uniform4fv(loc.memberTint,[...rgb,0]);
              gl.uniform1f(loc.alphaScale,active?.65:.22);
              gl.uniform3fv(loc.move,c.swapLineSides?moveOther:moveSelf);
              gl.uniform3fv(loc.moveB,c.swapLineSides?moveSelf:moveOther);
              c.lineGpu.draw();
            }
            gl.depthMask(true);
            gl.disable(gl.BLEND);
          }
        }
      }
      gl.bindVertexArray(null);
    }
    shadowKey=stamp;
  }
  return {install,installAssembly,draw,viewHeightFor};
}


let renderer=null, asset=null, pending=0, selected=-1, requested=0;
const isFoundry=catalogue.some(r=>Boolean(r.foundry));
const hasAttachments=catalogue.some(r=>Boolean(r.assembly));
const state={
  mode:"model", joint:-1, member:-1, contact:-1, isolate:false, detach:0,
  cardOpen:false, parts:false, pins:true, xray:true,
  team:"blue", spread:0, cut:100, axis:1, yaw:-1, pitch:.50, zoom:1, pan:[0,0,0]
};
const $all=selector=>Array.from(document.querySelectorAll(selector));
function fail(error) {
  $("error").hidden=false;
  $("error").textContent=String(error.message||error);
  $("busy").hidden=true;
}
function redraw(){
  if(!pending) pending = requestAnimationFrame(()=>{
    pending=0;
    try{renderer?.draw(state)}catch(e){fail(e)}
  });
}
function frameHeading(fr, compact) {
  const pitch=number(fr.mm/10)+" см";
  if(fr.index===0) return compact ? "Кадр 0 · основа ("+pitch+")" : "Кадр 0 · основа · "+pitch;
  const carrier="Кадр "+fr.index+" → носитель К"+fr.parent;
  const diff=fr.animParent!==fr.parent ? " (аним. К"+fr.animParent+")" : "";
  return compact ? carrier+diff+" ("+pitch+")" : carrier+diff+" · "+pitch;
}
function populateMembers(att) {
  const picker=$("member");
  picker.replaceChildren(new Option("Все узлы · "+att.members.length,-1));
  const multi=att.frames.length>1;
  for(const fr of att.frames) {
    let parentEl=picker;
    if(multi) {
      const grp=document.createElement("optgroup");
      grp.label=frameHeading(fr,true);
      picker.append(grp);
      parentEl=grp;
    }
    for(const m of fr.members) {
      const text=m.label+(m.label!==m.raw?" ("+m.raw+")":"")+" · "+number(m.count)+" яч.";
      parentEl.append(new Option(text,m.gid));
    }
  }
  picker.value=String(state.member);
}
function ensureAssembly(target) {
  if(!target || !target.entry.assembly) return null;
  if(!target.assembly) {
    target.assembly=Assembly.build(target,target.rawMembers,target.rawPins);
    renderer.installAssembly(target.assembly);
  }
  return target.assembly;
}
function selectMember(gid) {
  state.member=gid;
  state.contact=-1;
  if(gid<0) state.isolate=false;
  $("member").value=String(gid);
  renderControls();
}
function setToggle(name, value) {
  if(!(name in state)) return;
  const next=typeof value==="boolean" ? value : !state[name];
  state[name]=next;
  if(name==="parts" && next && asset && asset.entry.assembly) {
    const att=ensureAssembly(asset);
    if(att) populateMembers(att);
  }
  renderControls();
}
function makeSwatch(color) {
  const sw=document.createElement("span");
  sw.className="att-swatch";
  sw.style.background=color;
  return sw;
}
function renderAttachmentCard(att) {
  const card=$("attach-card"), toggle=$("attach-toggle");
  const showCard=Boolean(att) && (state.mode==="joints" || (state.mode==="model" && asset?.entry.foundry && state.parts));
  card.hidden=!showCard;
  toggle.hidden=!showCard;
  if(!showCard) return;
  card.dataset.open=String(state.cardOpen);
  toggle.setAttribute("aria-expanded",String(state.cardOpen));
  const sel=state.member>=0?att.members[state.member]:null;
  toggle.textContent=state.cardOpen
    ? "Скрыть"
    : sel ? "Связи · "+sel.contacts.length : "Узлы · "+att.members.length;
  card.replaceChildren();
  if(!sel) {
    const head=document.createElement("div");
    head.className="att-head";
    const title=document.createElement("div");
    title.className="att-title";
    title.textContent="Сборка узлов";
    head.append(title);
    const sub=document.createElement("div");
    sub.className="att-sub";
    const summaryBits=["Узлов "+att.members.length];
    if(att.frames.length>1) summaryBits.push("Кадров "+att.frames.length);
    summaryBits.push("Связей "+att.totalLinks);
    if(att.totalSocketFrames) summaryBits.push("Стыков "+att.totalSocketFrames);
    sub.textContent=summaryBits.join(" · ");
    card.append(head,sub);
    const listWrap=document.createElement("div");
    listWrap.className="att-list";
    const multi=att.frames.length>1;
    for(const fr of att.frames) {
      if(multi) {
        const g=document.createElement("div");
        g.className="att-group";
        g.textContent=frameHeading(fr,false);
        listWrap.append(g);
      }
      for(const m of fr.members) {
        const row=document.createElement("button");
        row.type="button";
        row.className="att-row";
        const nameBox=document.createElement("span");
        nameBox.className="att-row-name";
        const primary=document.createElement("span");
        primary.textContent=m.label;
        nameBox.append(primary);
        const tech=document.createElement("span");
        tech.className="att-id";
        tech.textContent=asset.entry.foundry ? m.nodeName : m.raw;
        nameBox.append(tech);
        const cnt=document.createElement("span");
        cnt.className="att-row-count";
        cnt.textContent=number(m.count);
        row.append(makeSwatch(m.color),nameBox,cnt);
        row.onclick=()=>selectMember(m.gid);
        listWrap.append(row);
      }
    }
    card.append(listWrap);
    return;
  }

  const head=document.createElement("div");
  head.className="att-head";
  const title=document.createElement("div");
  title.className="att-title";
  const nameSpan=document.createElement("span");
  nameSpan.textContent=sel.label;
  title.append(makeSwatch(sel.color),nameSpan);
  const back=document.createElement("button");
  back.type="button";
  back.className="att-mini";
  back.textContent="Все";
  back.onclick=()=>selectMember(-1);
  head.append(title,back);
  card.append(head);

  const idLine=document.createElement("div");
  idLine.className="att-id";
  idLine.textContent=asset.entry.foundry ? sel.nodeName : sel.raw;
  card.append(idLine);

  const pct=Math.max(1,Math.round(sel.count*100/Math.max(1,asset.entry.occupied)));
  const fr=att.frames[sel.frameIndex];
  const meta=document.createElement("div");
  meta.className="att-sub";
  const bits=[];
  if(att.frames.length>1) {
    bits.push(fr.index===0 ? "Кадр 0 · основа" : "Кадр "+fr.index+" → носитель К"+fr.parent);
  }
  bits.push("Шаг "+number(fr.mm/10)+" см");
  bits.push(number(sel.count)+" яч. ("+pct+"%)");
  meta.textContent=bits.join(" · ");
  card.append(meta);

  if(fr.index>0 && fr.parent!==fr.animParent) {
    const note=document.createElement("div");
    note.className="att-carrier";
    note.textContent="Физический носитель К"+fr.parent+" · кадр анимации К"+fr.animParent;
    card.append(note);
  }

  if(fr.index>0 && fr.socketCount>0) {
    const mountNote=document.createElement("div");
    mountNote.className="att-sub";
    mountNote.textContent="Опор кадра "+number(fr.socketCount)+" · держит от "+number(fr.mountMin)+
      " · "+(fr.releaseBase?"база отделяется":"база закреплена");
    card.append(mountNote);
  }

  const cWrap=document.createElement("div");
  cWrap.className="att-list";
  if(!sel.contacts.length) {
    const empty=document.createElement("div");
    empty.className="att-sub";
    empty.textContent="Отдельных креплений у этого узла нет";
    cWrap.append(empty);
  }
  let hasLink=false, hasSocket=false;
  sel.contacts.forEach((c,ci)=>{
    if(c.kind==="link") hasLink=true;
    else hasSocket=true;
    const other=att.members[c.otherGid];
    const item=document.createElement("div");
    item.className="att-contact";
    item.dataset.active=String(state.contact===ci);
    const btn=document.createElement("button");
    btn.type="button";
    btn.className="att-contact-btn";
    const top=document.createElement("span");
    top.className="att-contact-top";
    const dotEl=document.createElement("span");
    dotEl.className=c.kind==="socket"?"att-dot-socket":"att-dot-link";
    const partner=document.createElement("span");
    partner.textContent=other.label+(other.frameIndex!==sel.frameIndex?" (К"+other.frameIndex+")":"");
    top.append(dotEl,makeSwatch(other.color),partner);
    const detail=document.createElement("span");
    detail.className="att-contact-meta";
    if(c.kind==="link") {
      const dirTxt=c.role==="parent"?"держит":"от родителя";
      detail.textContent=dirTxt+" · штифтов "+number(c.pins)+" · порог "+number(c.threshold);
    } else {
      const dirTxt=c.role==="parent"?"несёт К"+c.frameIndex:"стык к К"+c.parentFrameIndex;
      const countTxt=c.pins<c.totalPins
        ? "опор "+number(c.pins)+" из "+number(c.totalPins)
        : "опор "+number(c.pins);
      detail.textContent=dirTxt+" · "+countTxt+" · порог "+number(c.threshold)+
        (c.releaseBase?" · отрыв базы":"");
    }
    btn.append(top,detail);
    btn.onclick=()=>{
      state.contact=state.contact===ci?-1:ci;
      renderControls();
    };
    const jump=document.createElement("button");
    jump.type="button";
    jump.className="att-jump";
    jump.textContent="→";
    jump.setAttribute("aria-label","Перейти к узлу "+other.label);
    jump.title="Перейти к узлу "+other.label;
    jump.onclick=()=>selectMember(other.gid);
    item.append(btn,jump);
    cWrap.append(item);
  });
  card.append(cWrap);

  if(hasLink || hasSocket) {
    const foot=document.createElement("div");
    foot.className="att-foot";
    if(hasLink) {
      const s=document.createElement("span");
      const d=document.createElement("span");
      d.className="att-dot-link";
      s.append(d,"Штифты в кадре");
      foot.append(s);
    }
    if(hasSocket) {
      const s=document.createElement("span");
      const d=document.createElement("span");
      d.className="att-dot-socket";
      s.append(d,"Опоры между кадрами");
      foot.append(s);
    }
    card.append(foot);
  }
}
function renderControls(){
  const model=state.mode==="model";
  const jointsMode=state.mode==="joints";
  const att=(jointsMode || (asset?.entry.foundry && state.parts))
    ? ensureAssembly(asset)
    : asset?.assembly || null;
  const foundryPartsInModel=model && Boolean(asset?.entry.foundry) && state.parts;
  const inspectMode=jointsMode || foundryPartsInModel;
  const single=(model && asset && asset.nodes.length<2) ||
               (jointsMode && att && att.members.length<2);
  for(const field of ["mode","axis","team"])for(const b of $all("[data-"+field+"]")) {
    b.setAttribute("aria-pressed",String(String(state[field])===b.dataset[field]));
  }
  for(const b of $all("[data-toggle]")) {
    const key=b.dataset.toggle;
    b.setAttribute("aria-pressed",String(Boolean(state[key])));
    if(key==="parts") b.hidden=!(asset?.entry.foundry);
    if(key==="pins" || key==="xray") b.hidden=!hasAttachments;
  }
  $("toggles").hidden=!(isFoundry || hasAttachments);
  $("teams").hidden=state.mode==="roles" || jointsMode || foundryPartsInModel;
  $("axes").hidden=model || jointsMode;
  $("joint").hidden=!(model && asset?.joints.length);
  $("member").hidden=!(inspectMode && Boolean(att));
  $("isolate").hidden=!(inspectMode && Boolean(att));
  $("isolate").disabled=Boolean(single || state.member<0);
  $("isolate").setAttribute("aria-pressed",String(state.isolate && state.member>=0));
  $("scrub").hidden=!($("joint").hidden && $("member").hidden);
  $("level").setAttribute("aria-label",model
    ? "Насколько раздвинуть детали"
    : jointsMode
      ? "Насколько отвести узел"
      : "Положение среза");
  $("legend").hidden=state.mode!=="roles";
  $("level").value=model?state.spread:jointsMode?state.detach:state.cut;
  $("level").disabled=Boolean(single);
  $("number").textContent=single?"—":$("level").value+"%";
  $("scrub").textContent=model?(single?"Единый узел":"Разнести узлы"):"Разрез";
  if(asset){
    const row=asset.entry;
    const steps=Array.from(new Set(row.frames.map(f=>f.mm/10))).join(" / ");
    $("category").textContent=row.category+"  ·  "+row.kind;
    $("name").textContent=row.name;
    $("metrics").textContent="Занятых ячеек "+number(row.occupied)+"  ·  Шаг "+steps+" см";
    $("launcher").textContent=row.foundry
      ? "Foundry · "+row.kind+" · "+asset.nodes.length+" узл."
      : "Gallery/"+row.kind+".cmd";
    const joint=model?asset.joints[state.joint]:null;
    if(inspectMode && att){
      const sel=state.member>=0?att.members[state.member]:null;
      const focused=sel && state.contact>=0?sel.contacts[state.contact]:null;
      if(focused){
        const partner=att.members[focused.otherGid];
        if(focused.kind==="link"){
          $("metrics").textContent="Связь с "+partner.label+"  ·  Штифтов "+number(focused.pins)+
            "  ·  Порог "+number(focused.threshold);
        }else{
          $("metrics").textContent="Стык К"+focused.frameIndex+" → К"+focused.parentFrameIndex+
            "  ·  Опор "+number(focused.pins)+(focused.pins<focused.totalPins?" из "+number(focused.totalPins):"")+
            "  ·  Порог "+number(focused.threshold);
        }
      }else if(sel){
        const pct=Math.max(1,Math.round(sel.count*100/Math.max(1,row.occupied)));
        const pinTotal=sel.contacts.reduce((s,c)=>s+c.pins,0);
        if(sel.contacts.length===1){
          const only=sel.contacts[0];
          $("metrics").textContent="Ячеек "+number(sel.count)+" ("+pct+"%)  ·  Шаг "+number(sel.mm/10)+
            " см  ·  Точек "+number(only.pins)+"  ·  Порог "+number(only.threshold);
        }else{
          $("metrics").textContent="Ячеек "+number(sel.count)+" ("+pct+"%)  ·  Шаг "+number(sel.mm/10)+
            " см  ·  Связей "+sel.contacts.length+"  ·  Точек "+number(pinTotal);
        }
      }else if(att.frames.length>1){
        $("metrics").textContent="Узлов "+att.members.length+"  ·  Кадров "+att.frames.length+
          "  ·  Связей "+att.totalLinks+"  ·  Стыков "+att.totalSocketFrames+"  ·  Шаг "+steps+" см";
      }else{
        $("metrics").textContent="Узлов "+att.members.length+"  ·  Связей "+att.totalLinks+
          "  ·  Ячеек "+number(row.occupied)+"  ·  Шаг "+steps+" см";
      }
      $("description").textContent=jointsMode
        ? "Статическая схема узлов и их креплений из скомпилированной сборки. Просмотр показывает граф связей и пороги удержания. Энергия взрыва и реальные повреждения здесь не рассчитываются."
        : "Модель Foundry с окраской по узлам конструкции. Выберите узел на панели или откройте вкладку «Крепления».";
    }else if(joint){
      $("metrics").textContent="Деталей в узле "+number(joint.solids)+"  ·  Пар касания "+number(joint.contacts);
      $("description").textContent="Разрыв одной связи. Ползунок отодвигает весь отделившийся узел. Полёт не моделируется.";
    }else if(row.foundry){
      if(model) {
        $("metrics").textContent="Узлов "+asset.nodes.length+"  ·  Кадров "+row.frames.length+
          "  ·  Ячеек "+number(row.occupied)+"  ·  Шаг "+steps+" см";
        $("description").textContent="Собранная модель Foundry из узлов конструкции. Освещение и материалы в игре могут отличаться.";
      } else {
        $("description").textContent="Физические ячейки модели Foundry в покое. Срез проходит по центрам ячеек.";
      }
    }else $("description").textContent=model ?
      (row.registered?"GLB с исходным корпусом и объёмными деталями.":"Исходный GLB до привязки к сетке.")+" Материалы в игре могут отличаться." :
      "Физические ячейки из игры в исходной позе. Срез проходит по центрам ячеек.";
  }
  renderAttachmentCard(att);
  redraw();
}
function camera(view){
  const pos={iso:[-1,.50],top:[-Math.PI/2,Math.PI/2],side:[-Math.PI/2,0],front:[0,0]}[view];
  state.yaw=pos[0];state.pitch=pos[1];state.zoom=1;state.pan=[0,0,0];
  redraw();
}
function panBy(dx, dy) {
  if(!asset || !renderer || !canvas.clientHeight) return;
  const split=state.mode==="model"?state.spread/100:state.mode==="joints"?state.detach/100:0;
  const {height}=renderer.viewHeightFor(asset,canvas.clientWidth,canvas.clientHeight,split,state.zoom);
  const dir=[Math.cos(state.yaw)*Math.cos(state.pitch),Math.sin(state.pitch),Math.sin(state.yaw)*Math.cos(state.pitch)];
  const right=[Math.sin(state.yaw),0,-Math.cos(state.yaw)];
  const up=unit(cross(dir,right));
  const perPx=(2*height)/Math.max(1,canvas.clientHeight);
  const next=add(state.pan,add(scale(right,-dx*perPx),scale(up,dy*perPx)));
  const lim=asset.radius*2.0;
  const len=lengthOf(next);
  state.pan=len>lim ? scale(next,lim/len) : next;
  redraw();
}
const normalized=s=>s.toLocaleLowerCase("ru-RU").replaceAll("ё","е").replaceAll("т","t");
const list=$("list");
const fmt=i=>String(i+1).padStart(2,"0");
function menu() {
  const match=normalized($("find").value.trim());
  let group="";
  list.replaceChildren();
  catalogue.forEach(({category,kind,name},i)=>{
    if(!normalized(name+" "+kind).includes(match))return;
    if(category!==group){
      const h=document.createElement("h2");
      h.textContent=category;
      list.append(h);
      group=category;
    }
    const b=document.createElement("button"),n=document.createElement("span");
    n.className="num";
    n.textContent=fmt(i);
    b.append(n,name);
    b.dataset.index=i;
    b.setAttribute("aria-current",String(i===selected));
    b.onclick=()=>load(i);
    list.append(b);
  });
  $("empty").hidden=!!group;
}
function findKindIndex(hashText) {
  const raw=decodeURIComponent(hashText.replace(/^#/,"")).trim();
  if(!raw) return -1;
  let i=catalogue.findIndex(r=>r.kind===raw);
  if(i>=0) return i;
  const low=raw.toLowerCase();
  return catalogue.findIndex(r=>r.kind.toLowerCase()===low);
}
async function load(i) {
  const entry=catalogue[i], generation=++requested;
  $("busy").hidden=false;
  $("error").hidden=true;
  try {
    const tasks=[unpack(entry.glb),unpack(entry.cells)];
    if(entry.assembly) tasks.push(unpack(entry.assembly.members),unpack(entry.assembly.pins));
    const [glb,cells,rawMembers,rawPins]=await Promise.all(tasks);
    if(generation!==requested)return;
    const decoded=decode(entry,glb,cells);
    decoded.rawMembers=rawMembers||null;
    decoded.rawPins=rawPins||null;
    decoded.assembly=null;
    renderer.install(decoded);
    asset=decoded;
    selected=i;
    $("index").textContent=fmt(i)+" / "+catalogue.length;
    $("compact").value=i;
    $all("nav button").forEach(b=>b.setAttribute("aria-current",String(Number(b.dataset.index)===i)));
    if(location.hash!=="#"+entry.kind) {
      // Some local-file viewers disallow replaceState on file:// origins.
      try {history.replaceState(null,"","#"+entry.kind)}catch{ /* still usable offline */ }
    }
    camera("iso");
    state.spread=0;
    state.joint=-1;
    state.member=-1;
    state.contact=-1;
    state.isolate=false;
    state.detach=0;
    if(state.mode==="joints" && !entry.assembly) state.mode="model";
    $("joint").replaceChildren(new Option("Разборка · все узлы",-1));
    decoded.joints.forEach((v,j)=>$("joint").add(new Option("Отделить · "+v.title,j)));
    if(entry.assembly && (entry.foundry || state.mode==="joints")) {
      const att=ensureAssembly(decoded);
      if(att) populateMembers(att);
    }
    renderControls();
    $("busy").hidden=true;
  }catch(e){if(generation===requested)fail(e)}
}
function magnify(multiplier){
  state.zoom=clamp(state.zoom*multiplier,.45,6);
  redraw();
}
function mode(name){
  if(name==="joints" && (!hasAttachments || (asset && !asset.entry.assembly))) return;
  state.mode=name;
  if(name==="roles" && state.cut===100)state.cut=54;
  if(name==="joints" && asset) {
    const att=ensureAssembly(asset);
    if(att) populateMembers(att);
  }
  renderControls();
}

window.__FLEET_PROBE__ = {
  version: 2,
  isFoundry: () => isFoundry,
  hasAttachments: () => hasAttachments,
  count: () => catalogue.length,
  kinds: () => catalogue.map(r => r.kind),
  state: () => ({
    index: selected,
    kind: asset ? asset.entry.kind : null,
    mode: state.mode,
    team: state.team,
    axis: state.axis,
    cut: state.cut,
    spread: state.spread,
    detach: state.detach,
    member: state.member,
    contact: state.contact,
    joint: state.joint,
    isolate: state.isolate,
    parts: state.parts,
    pins: state.pins,
    xray: state.xray,
    cardOpen: state.cardOpen,
    yaw: state.yaw,
    pitch: state.pitch,
    zoom: state.zoom,
    pan: [...state.pan]
  }),
  summary: () => {
    if (!asset) return null;
    const att = asset.assembly || (asset.entry.assembly ? ensureAssembly(asset) : null);
    return {
      kind: asset.entry.kind,
      name: asset.entry.name,
      category: asset.entry.category,
      foundry: Boolean(asset.entry.foundry),
      occupied: asset.entry.occupied,
      frameCount: asset.frames.length,
      nodeCount: asset.nodes.length,
      nodes: asset.nodes.map(n => ({
        group: n.groupIndex,
        name: n.name,
        frame: n.frameIndex,
        member: n.memberName,
        local: n.localIndex,
        gid: n.gid
      })),
      frames: asset.entry.frames.map((f, fi) => ({
        frame: fi,
        mm: f.mm,
        size: f.size,
        animParent: f.parent,
        carrierParent: att ? att.frames[fi].parent : f.parent
      })),
      assembly: att ? {
        memberCount: att.members.length,
        frameCount: att.frames.length,
        totalLinks: att.totalLinks,
        totalSocketFrames: att.totalSocketFrames,
        totalSockets: att.totalSockets,
        carrierDiffers: att.frames
          .filter((f, fi) => fi > 0 && f.parent !== asset.entry.frames[fi].parent)
          .map(f => ({ frame: f.index, carrier: f.parent, animParent: f.animParent })),
        members: att.members.map(m => ({
          gid: m.gid,
          frame: m.frameIndex,
          local: m.localIndex,
          raw: m.raw,
          nodeName: m.nodeName,
          label: m.label,
          count: m.count,
          contactCount: m.contacts.length,
          contacts: m.contacts.map(c => ({
            kind: c.kind,
            role: c.role,
            otherGid: c.otherGid,
            otherRaw: att.members[c.otherGid].raw,
            frame: c.frameIndex,
            parentFrame: c.parentFrameIndex,
            pins: c.pins,
            totalPins: c.totalPins,
            threshold: c.threshold,
            releaseBase: c.releaseBase
          }))
        }))
      } : null
    };
  },
  loadKind: async kind => {
    const idx = catalogue.findIndex(r => r.kind === kind);
    if (idx < 0) throw Error("Неизвестная модель " + kind);
    await load(idx);
    return idx;
  },
  setMode: name => { mode(name); },
  setToggle: (name, value) => { setToggle(name, value); },
  selectMember: gid => { selectMember(gid); },
  selectContact: ci => { state.contact = ci; renderControls(); },
  setPan: (px, py, pz) => { state.pan = [px, py, pz]; redraw(); },
  setCamera: (yaw, pitch, zoom, pan) => {
    if (typeof yaw === "number") state.yaw = yaw;
    if (typeof pitch === "number") state.pitch = pitch;
    if (typeof zoom === "number") state.zoom = clamp(zoom, .45, 6);
    if (Array.isArray(pan) && pan.length === 3) state.pan = [...pan];
    redraw();
  },
  drawNow: () => { renderer?.draw(state); }
};

try{
  renderer=createRenderer(canvas);
  if(isFoundry) $("subtitle").textContent="Каталог моделей · Foundry";
  const jointsTab=document.querySelector('[data-mode="joints"]');
  if(jointsTab) jointsTab.hidden=!hasAttachments;
  catalogue.forEach((v,i)=>$("compact").add(new Option(v.name,i)));
  $("compact").onchange=e=>load(Number(e.target.value));
  $all("#legend i").forEach((el,i)=>el.style.background=roles[i]);
  $("find").oninput=menu;
  $("joint").onchange=e=>{
    state.joint=Number(e.target.value);
    const joint=asset.joints[state.joint];
    if(joint){
      const [x,y,z]=joint.direction;
      state.spread=86;
      state.yaw=y===1?-1:Math.atan2(z,x)+1.08;
      state.pitch=y===1 ? .24 : .48;
      state.zoom=1;
      state.pan=[0,0,0];
    }else{
      state.spread=0;
      camera("iso");
    }
    renderControls();
  };
  $("member").onchange=e=>selectMember(Number(e.target.value));
  $("isolate").onclick=()=>{
    if(state.member<0) return;
    state.isolate=!state.isolate;
    renderControls();
  };
  $("attach-toggle").onclick=()=>{
    state.cardOpen=!state.cardOpen;
    renderControls();
  };
  $("level").oninput=e=>{
    const field=state.mode==="model"?"spread":state.mode==="joints"?"detach":"cut";
    state[field]=Number(e.target.value);
    $("number").textContent=e.target.value+"%";
    redraw();
  };
  $all("[data-mode]").forEach(b=>b.onclick=()=>mode(b.dataset.mode));
  $all("[data-toggle]").forEach(b=>b.onclick=()=>setToggle(b.dataset.toggle));
  $all("[data-team]").forEach(b=>b.onclick=()=>{state.team=b.dataset.team;renderControls()});
  $all("[data-axis]").forEach(b=>b.onclick=()=>{state.axis=Number(b.dataset.axis);renderControls()});
  $all("[data-view]").forEach(b=>b.onclick=()=>camera(b.dataset.view));
  $all("[data-action]").forEach(b=>b.onclick=()=>{
    switch(b.dataset.action){
      case "minus":magnify(.8);break;
      case "plus":magnify(1.25);break;
      case "left":state.yaw-=Math.PI/8;break;
      case "right":state.yaw+=Math.PI/8;break;
    }
    redraw();
  });
  const held=new Map();
  let panPointer=-1;
  canvas.addEventListener("contextmenu",e=>e.preventDefault());
  canvas.onpointerdown=e=>{
    canvas.setPointerCapture(e.pointerId);
    held.set(e.pointerId,[e.clientX,e.clientY]);
    if(e.button===1 || e.button===2 || e.shiftKey) panPointer=e.pointerId;
  };
  canvas.onpointermove=e=>{
    const from=held.get(e.pointerId);
    if(!from)return;
    const to=[e.clientX,e.clientY];
    held.set(e.pointerId,to);
    if(held.size>1) {
      const other=Array.from(held.values()).find(p=>p!==to);
      const prevMid=[(from[0]+other[0])*.5,(from[1]+other[1])*.5];
      const nextMid=[(to[0]+other[0])*.5,(to[1]+other[1])*.5];
      const ratio=lengthOf(add(to,neg(other)))/Math.max(1,lengthOf(add(from,neg(other))));
      magnify(ratio);
      panBy(nextMid[0]-prevMid[0],nextMid[1]-prevMid[1]);
    }else if(panPointer===e.pointerId || e.shiftKey || (e.buttons & 6)) {
      panBy(to[0]-from[0],to[1]-from[1]);
    }else{
      state.yaw+=(to[0]-from[0])*.009;
      state.pitch=clamp(state.pitch+(to[1]-from[1])*.009,-1.55,Math.PI/2);
      redraw();
    }
  };
  const releasePointer=e=>{
    held.delete(e.pointerId);
    if(panPointer===e.pointerId) panPointer=-1;
  };
  canvas.onlostpointercapture=canvas.onpointerup=canvas.onpointercancel=releasePointer;
  canvas.addEventListener("wheel",e=>{e.preventDefault();magnify(Math.exp(-e.deltaY*.0012))},{passive:false});
  canvas.addEventListener("webglcontextlost",e=>{e.preventDefault();fail(Error("Прервано соединение с видеокартой."))});
  canvas.addEventListener("webglcontextrestored",()=>{
    try{renderer=createRenderer(canvas);load(Math.max(0,selected))}catch(e){fail(e)}
  });
  new ResizeObserver(redraw).observe(canvas);
  window.addEventListener("hashchange",()=>{
    const idx=findKindIndex(location.hash);
    if(idx>=0 && idx!==selected) {
      load(idx);
      list.querySelector('[data-index="'+idx+'"]')?.scrollIntoView({block:"nearest"});
    }
  });
  document.addEventListener("keydown",e=>{
    if(e.target.matches("input,select") || e.altKey || e.ctrlKey || e.metaKey)return;
    if(e.key==="Escape" && (state.mode==="joints" || (state.mode==="model" && state.parts))) {
      if(state.contact>=0) { state.contact=-1; renderControls(); e.preventDefault(); return; }
      if(state.member>=0) { selectMember(-1); e.preventDefault(); return; }
    }
    if(e.shiftKey) {
      if(e.key==="ArrowLeft") panBy(-28,0);
      else if(e.key==="ArrowRight") panBy(28,0);
      else if(e.key==="ArrowUp") panBy(0,-28);
      else if(e.key==="ArrowDown") panBy(0,28);
      else return;
      e.preventDefault();return;
    }
    if(e.key==="ArrowLeft")state.yaw-=.17;
    else if(e.key==="ArrowRight")state.yaw+=.17;
    else if(e.key==="ArrowUp")state.pitch=Math.min(Math.PI/2,state.pitch+.11);
    else if(e.key==="ArrowDown")state.pitch=Math.max(-1.55,state.pitch-.11);
    else if(e.key==="+" || e.key==="=")magnify(1.2);
    else if(e.key==="-" || e.key==="_")magnify(.84);
    else if(e.key==="Home")camera("iso");else return;
    e.preventDefault();redraw();
  });
  menu();
  const i=findKindIndex(location.hash);
  load(Math.max(0,i));
  if(i>=0)list.querySelector('[data-index="'+i+'"]')?.scrollIntoView({block:"nearest"});
}catch(e){fail(e)}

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

// Read the validated, embedded Studio subset. No network or local file access.
function decode(entry, raw, grid) {
  const span = new DataView(raw.buffer).getUint32(12,true);
  const doc = JSON.parse(new TextDecoder().decode(raw.subarray(20,20+span)));
  const extra = doc.asset.extras;
  const read = index => {
    const a=doc.accessors[index], view=doc.bufferViews[a.bufferView];
    const start=28+span+(view.byteOffset || 0)+(a.byteOffset || 0);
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
  const box=bounds();
  const totals=Array(entry.joints.length+1).fill(0);
  const nodes=doc.scenes[doc.scene || 0].nodes.map(id=>{
    const node=doc.nodes[id], local=bounds();
    const transform=node.matrix || identity(scale(root.origin,pitch));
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
    return {transform, surfaces, centre:local.middle()};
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
  return asset.base.map((src,i)=>{
    const colour=i?src:tint;
    const value=Math.max(.58,...colour);
    const strength=(asset.strengths[i] || 0)/255;
    const rgb=colour.map((c,j)=>c+(value*pigment[j]-c)*strength);
    return [...rgb,[5,7,12].includes(i+1)?1:0];
  }).flat();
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
uniform vec4 colours[15];
uniform vec3 roles[5];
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
  if(mesh==1) {
    int face=int(side.x);
    int d=face/2;
    uv=vec2(gl_VertexID%2, gl_VertexID/2);
    p=cell.xyz;
    p[d]+=float(face%2);
    p[(d+1)%3]+=uv.x;
    p[(d+2)%3]+=uv.y;
    norm=vec3(0.);
    norm[d]=float(face%2)*2.-1.;
    int code=int(side.y);
    int role=code%8-1;
    pigment=colours[int(cell.w)-1];
    if(systems) pigment=vec4(roles[role],role>0?.36:0.);
    else if(code>=8) pigment.rgb=mix(pigment.rgb,vec3(.90,.70,.38),.44);
  }
  world=(frame*vec4(p,1.)).xyz+move;
  n=mat3(frame)*norm;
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
  vec3 N=normalize(n);
  float NoL=max(dot(lamp,N),0.);
  float occlusion=shadow(NoL);
  if(mesh==2) {
    outPixel=vec4(.02,.05,.08,.51*occlusion);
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
  if(mesh==1) {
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
    for (const key of ["view","lightSpace","frame","mesh","move","colours","roles","systems",
                       "slot","lamp","eye","rough","shadows"]) loc[key]=gl.getUniformLocation(prog,key);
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
  const ground=batch({
    pos:new Float32Array([-1,0,-1,-1,0,1,1,0,1,1,0,-1]),
    normal:new Float32Array([0,1,0,0,1,0,0,1,0,0,1,0]),
    indices:new Uint16Array([0,1,2,2,3,0])
  });
  let shapes=[], cells=[], key="", object=null, shadowKey="";
  function install(asset) {
    gl.bindVertexArray(null);
    for(const item of [...shapes,...cells])item.gpu.remove();
    shapes=[];cells=[];key="";shadowKey="";object=asset;
    for(const node of asset.nodes)for(const item of node.surfaces) {
      shapes.push({gpu:batch(item),slot:item.slot-1,rough:item.rough,
                   transform:node.transform,offset:node.offset,owner:item.owner});
    }
  }
  function draw(state) {
    const {mode,team,yaw,pitch,zoom,spread,cut,axis}=state;
    const o=object;
    if(!o || !canvas.clientWidth || !canvas.clientHeight)return;
    const dpr=Math.min(window.devicePixelRatio || 1,2,2400/canvas.clientWidth);
    const w=Math.round(canvas.clientWidth*dpr), h=Math.round(canvas.clientHeight*dpr);
    if(canvas.width!==w || canvas.height!==h){canvas.width=w;canvas.height=h}
    const model=mode==="model", split=model?spread/100:0;
    const nextKey=axis+"/"+cut;
    if(!model && nextKey!==key) {
      cells.forEach(({gpu})=>gpu.remove());
      cells=[];
      const limit=cut===100?Infinity:o.box.lo[axis]+o.extent[axis]*cut*.01;
      for(const frame of o.frames){
        const faces=sides(frame,axis,limit);
        if(faces.length)cells.push({transform:frame.transform,gpu:batch(faces,true)});
      }
      key=nextKey;
    }
    const parts=model?shapes:cells;
    const joint=model?o.joints[state.joint]:null;
    const dir=[Math.cos(yaw)*Math.cos(pitch),Math.sin(pitch),Math.sin(yaw)*Math.cos(pitch)];
    const right=[Math.sin(yaw),0,-Math.cos(yaw)];
    const r=o.radius*(1+.37*split);
    const mid=joint?add(o.mid,scale(joint.offset,split*.5)):o.mid;
    const height=r*Math.max(1.13,1.17*h/w)/zoom;
    const view=ortho(dir,right,mid,height*w/h,height,r*4,h<400?-.08:-.045);
    const light=ortho(lamp,unit(cross([0,1,0],lamp)),mid,r*1.35,r*1.35,r*3);
    const stamp=model ? "mesh/"+spread+"/"+state.joint : "grid/"+key;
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
      gl.uniform1i(loc.mesh,model?0:1);
      gl.uniform1i(loc.slot,0);
      gl.uniform1f(loc.rough,.62);
      gl.uniform3f(loc.move,0,0,0);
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
      if(!isDepth && dir[1]>.05 && split===0) {
        const floor=identity([o.mid[0],o.box.lo[1]-.008*r,o.mid[2]]);
        floor[0]=floor[10]=r*3.4;
        gl.uniformMatrix4fv(loc.frame,false,floor);
        gl.uniform3f(loc.move,0,0,0);
        gl.uniform1i(loc.mesh,2);
        ground.draw();
      }
      gl.bindVertexArray(null);
    }
    shadowKey=stamp;
  }
  return {install,draw};
}


let renderer=null, asset=null, pending=0, selected=-1, requested=0;
const state={mode:"model", joint:-1, team:"blue", spread:0, cut:100, axis:1,
             yaw:-1, pitch:.50, zoom:1};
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
function renderControls(){
  const model=state.mode==="model";
  const single=model && asset && asset.nodes.length<2;
  for(const field of ["mode","axis","team"])for(const b of $all("[data-"+field+"]")) {
    b.setAttribute("aria-pressed",String(String(state[field])===b.dataset[field]));
  }
  $("teams").hidden=state.mode==="roles";
  $("axes").hidden=model;
  $("joint").hidden=!(model && asset?.joints.length);
  $("scrub").hidden=!$("joint").hidden;
  $("level").setAttribute("aria-label",model?"Насколько раздвинуть детали":"Положение среза");
  $("legend").hidden=state.mode!=="roles";
  $("level").value=model?state.spread:state.cut;
  $("level").disabled=Boolean(single);
  $("number").textContent=single?"—":$("level").value+"%";
  $("scrub").textContent=model?(single?"Единый узел":"Разнести узлы"):"Разрез";
  if(asset){
    const row=asset.entry;
    const steps=Array.from(new Set(row.frames.map(f=>f.mm/10))).join(" / ");
    $("category").textContent=row.category+"  ·  "+row.kind;
    $("name").textContent=row.name;
    $("metrics").textContent="Занятых ячеек "+number(row.occupied)+"  ·  Шаг "+steps+" см";
    $("launcher").textContent="Gallery/"+row.kind+".cmd";
    const joint=model?asset.joints[state.joint]:null;
    if(joint){
      $("metrics").textContent="Деталей в узле "+number(joint.solids)+"  ·  Пар касания "+number(joint.contacts);
      $("description").textContent="Разрыв одной связи. Ползунок отодвигает весь отделившийся узел. Полёт не моделируется.";
    }else $("description").textContent=model ?
      (row.registered?"GLB с исходным корпусом и объёмными деталями.":"Исходный GLB до привязки к сетке.")+" Материалы в игре могут отличаться." :
      "Физические ячейки из игры в исходной позе. Срез проходит по центрам ячеек.";
  }
  redraw();
}
function camera(view){
  const pos={iso:[-1,.50],top:[-Math.PI/2,Math.PI/2],side:[-Math.PI/2,0],front:[0,0]}[view];
  state.yaw=pos[0];state.pitch=pos[1];state.zoom=1;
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
async function load(i) {
  const entry=catalogue[i], generation=++requested;
  $("busy").hidden=false;
  $("error").hidden=true;
  try {
    const [glb,cells]=await Promise.all([unpack(entry.glb),unpack(entry.cells)]);
    if(generation!==requested)return;
    const decoded=decode(entry,glb,cells);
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
    $("joint").replaceChildren(new Option("Разборка · все узлы",-1));
    decoded.joints.forEach((v,j)=>$("joint").add(new Option("Отделить · "+v.title,j)));
    renderControls();
    $("busy").hidden=true;
  }catch(e){if(generation===requested)fail(e)}
}
function magnify(multiplier){
  state.zoom=clamp(state.zoom*multiplier,.52,5);
  redraw();
}
function mode(name){
  state.mode=name;
  if(name==="roles" && state.cut===100)state.cut=54;
  renderControls();
}
try{
  renderer=createRenderer(canvas);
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
    }else{
      state.spread=0;
      camera("iso");
    }
    renderControls();
  };
  $("level").oninput=e=>{
    state[state.mode==="model"?"spread":"cut"]=Number(e.target.value);
    $("number").textContent=e.target.value+"%";
    redraw();
  };
  $all("[data-mode]").forEach(b=>b.onclick=()=>mode(b.dataset.mode));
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
  canvas.onpointerdown=e=>{
    canvas.setPointerCapture(e.pointerId);
    held.set(e.pointerId,[e.clientX,e.clientY]);
  };
  canvas.onpointermove=e=>{
    const from=held.get(e.pointerId);
    if(!from)return;
    const to=[e.clientX,e.clientY];
    held.set(e.pointerId,to);
    if(held.size>1) {
      const other=Array.from(held.values()).find(p=>p!==to);
      const ratio=lengthOf(add(to,neg(other)))/Math.max(1,lengthOf(add(from,neg(other))));
      magnify(ratio);
    }else{
      state.yaw+=(to[0]-from[0])*.009;
      state.pitch=clamp(state.pitch+(to[1]-from[1])*.009,-1.55,Math.PI/2);
      redraw();
    }
  };
  canvas.onlostpointercapture=canvas.onpointerup=canvas.onpointercancel=e=>held.delete(e.pointerId);
  canvas.addEventListener("wheel",e=>{e.preventDefault();magnify(Math.exp(-e.deltaY*.0012))},{passive:false});
  canvas.addEventListener("webglcontextlost",e=>{e.preventDefault();fail(Error("Прервано соединение с видеокартой."))});
  canvas.addEventListener("webglcontextrestored",()=>{
    try{renderer=createRenderer(canvas);load(Math.max(0,selected))}catch(e){fail(e)}
  });
  new ResizeObserver(redraw).observe(canvas);
  document.addEventListener("keydown",e=>{
    if(e.target.matches("input,select") || e.altKey || e.ctrlKey || e.metaKey)return;
    if(e.key==="ArrowLeft")state.yaw-=.17;
    else if(e.key==="ArrowRight")state.yaw+=.17;
    else if(e.key==="ArrowUp")state.pitch=Math.min(Math.PI/2,state.pitch+.11);
    else if(e.key==="ArrowDown")state.pitch=Math.max(-1.55,state.pitch-.11);
    else if(e.key==="Home")camera("iso");else return;
    e.preventDefault();redraw();
  });
  menu();
  const i=catalogue.findIndex(r=>r.kind===location.hash.slice(1));
  load(Math.max(0,i));
  if(i>=0)list.querySelector('[data-index="'+i+'"]')?.scrollIntoView({block:"nearest"});
}catch(e){fail(e)}

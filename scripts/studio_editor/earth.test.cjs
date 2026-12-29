/* Pure CPU tests. These use synthetic texture records and no external assets. */
"use strict";
const assert=require("node:assert/strict");
const {test}=require("node:test");
const earth=require("./earth.js");
const layout=require("./layout.js");
const viewport=require("./viewport.js");

function fixture() {
  const data={palette:{rock:"#9099a8"},items:[
    {id:"rock",type:"object",title:"Block",models:[{
      variant:"default",scale:1,size:[30,18,24],step:[1,1],
      boxes:[[0,0,0,30,18,24,"rock"]]
    }]}
  ]};
  const L=layout(data,{reserved:[[64,0,96,256]]});
  const map=Array.from({length:16},(_,j)=>Array.from({length:16},(_,i)=>
    [i<8?80:100,j<8?i<8?"grass":"rock":i<8?"ore":"sand"]));
  // A legal pad reaching exactly to a change of level.
  const list=[{id:"rock",scale:1,variant:"default",yaw:0,at:[226,160]}];
  return {data,L,map,list};
}

function canvas(w=260,h=200) {
  const noop=()=>{};
  const ctx={clearRect:noop,beginPath:noop,lineTo:noop,moveTo:noop,closePath:noop,
    fill:noop,stroke:noop,save:noop,restore:noop,transform:noop,
    drawImage:noop,putImageData:noop,
    createImageData:(x,y)=>({data:new Uint8ClampedArray(x*y*4)})};
  return {width:w,height:h,getContext:()=>ctx};
}

test("grade, pad, centre heights and export stay registered",()=>{
  const {L,map,list}=fixture(),before=L.write(list,map);
  const api=earth(L), mesh=api.bake(map,list,77);
  const seen=new Set(mesh.indices.subarray(0,mesh.edge));
  let centres=0,pad=0,slope=0;
  for(const i of seen) {
    const [x,y,z,u,v,s]=mesh.vertices.subarray(i*6,i*6+6);
    assert.ok(y>=3 && y<=23 && u>=0 && v>=0 && s>0);
    if(x%32===16 && z%32===16) {
      assert.equal(y,L.ground(map,x,z)-77);
      centres++;
    }
    if(x>=226 && x<=256 && z>=160 && z<=184) {
      assert.equal(y,3);
      pad++;
    }
    if(y>3 && y<23) slope++;
  }
  assert.equal(centres,256);
  assert.ok(slope>0 && pad>0);
  assert.ok(mesh.indices.every(id=>id*6<mesh.vertices.length));
  assert.equal(L.write(list,map),before);
  assert.equal(api.bake(map,[],77).atlas,mesh.atlas);
  const changed=L.brush(map,new Set([0]),"sand",null);
  assert.notEqual(api.bake(changed,[],77).atlas,mesh.atlas);
  assert.equal(L.write(list,map),before);
});

test("a continuous skin shares depth with the light pass and consumes local WPK3 colour",()=>{
  const {L,map}=fixture();
  const rgba=Uint8Array.of(64,64,64,255,190,190,190,255,190,190,190,255,64,64,64,255);
  const api=earth(L,{stone:{side:2,rgba}}),mesh=api.bake(map,[],77);
  const bare=earth(L).bake(map,[],77);
  assert.ok(mesh.atlas.top.some((c,i)=>c!==bare.atlas.top[i]));
  const w=128,h=w,n=w*h;
  const cam={k:.25,x:[.25,0,0],z:[0,.25,0],y:[0,0,1],o:[0,0,0]};
  const light={w,h,depth:new Float32Array(n)};
  const frame={w,h,pixels:new Uint8ClampedArray(4*n),owners:new Int16Array(n),
    depth:new Float32Array(n).fill(-Infinity)};
  api.draw(light,cam,mesh);
  api.draw(frame,cam,mesh);
  assert.deepEqual(frame.depth,light.depth);
  assert.ok(frame.owners.every(o=>o===-2));
  assert.ok(frame.depth.every(h=>h>=3 && h<=23));
  assert.ok(frame.pixels.every((v,i)=>i%4!==3 || v===255));
  const green=(24*w+24)*4, sand=(99*w+99)*4;
  assert.ok(frame.pixels[green+1]>frame.pixels[green]);
  assert.ok(frame.pixels[sand]>frame.pixels[sand+2]);
});

test("Plan and Physics keep physical cells, 3D caches the skin and preserves placement picking",()=>{
  const {L,data,map,list}=fixture();
  global.document={createElement:()=>canvas()};
  const api=viewport(L,data), target=canvas();
  const scene=api.bake(list,false,map,true), raw=api.bake(list,false,map,false);
  assert.equal(raw.oblique,null);
  assert.equal(scene.objects.filter(o=>o.index===-2).length,256);
  assert.deepEqual(scene.objects,raw.objects);
  const view=api.fitView(scene.extent,target.width,target.height);
  const plan=api.fitView(scene.extent,target.width,target.height,true);
  const old=api.render(target,raw,plan).owners.slice();
  assert.deepEqual(api.render(target,scene,plan).owners,old);
  const visual=scene.oblique();
  const hit=api.render(target,scene,view);
  assert.ok(hit.owners.includes(0) && hit.owners.includes(-2));
  assert.equal(scene.oblique(),visual);
  assert.ok(visual.objects.every(o=>o.index!==-2));
  const [x,y]=hit.cam.project(272,23,112);
  const p=api.terrainPoint(scene,hit.cam,x,y);
  assert.ok(Math.abs(p[0]-272)+Math.abs(p[1]-112)<1e-6);
  assert.deepEqual(api.render(target,scene,plan).owners,old);
});

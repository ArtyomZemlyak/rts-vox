/* Node CPU checks, no browser, project data or GPU required. */
const assert = require("node:assert/strict");
const {readFileSync} = require("node:fs");
const {join} = require("node:path");
const {test} = require("node:test");
const vm = require("node:vm");
const context = vm.createContext({
  atob:s=>Buffer.from(s,"base64").toString("latin1"),
  document:{createElement:()=>({getContext:()=>({
    createImageData:(w,h)=>({data:new Uint8ClampedArray(4*w*h)}),putImageData:()=>{}
  })})}
});
for(const f of ["body_preview.js","viewport.js"])
  vm.runInContext(readFileSync(join(__dirname,f),"utf8"),context);
function fixture(group=0,count=1) {
  // +Y face, +X tangent. A single triangle with non-square world extents.
  const v=Buffer.alloc(42);
  for(const [i,[x,z]] of [[0,0],[0,65535],[65535,0]].entries()) {
    v.writeUInt16LE(x,14*i);v.writeUInt16LE(32768,14*i+2);
    v.writeUInt16LE(z,14*i+4);
    v.set([128,255,127,64],14*i+10);
  }
  const indices=Buffer.alloc(3*count);
  for(let i=0;i<count;i++) indices.set([i?3:0,2,2],3*i);
  const counts=[0,0,0,0]; counts[group]=count;
  return {
    models:{"ranger/default/1":["a","t"],"ranger/default/2":["a","t"]},
    meshes:{a:{vertices:v.toString("base64"),indices:indices.toString("base64"),
               counts,uv:[0,0,1,1]}},
    atlases:{t:{side:1,pixels:Buffer.from([0xff,0xff,0xa0,0x88]).toString("base64")}}
  };
}
const cam={x:[1,0,0],y:[0,0,1],z:[0,1,0],project:(x,y,z)=>[x,z,y]};
function buffers() {
  const w=48,h=48;
  return {w,h,pixels:new Uint8ClampedArray(w*h*4),owners:new Int16Array(w*h).fill(-1),
          depth:new Float32Array(w*h).fill(-Infinity)};
}
function instance(api,yaw=0,scale=1,ally=true) {
  const objects=[];
  const p={id:"ranger",variant:"default",scale,yaw,allied:ally};
  const d=yaw%2?[8,6,16]:[16,6,8];
  assert.ok(api.place(objects,p,9,[2,1,2],d.map(x=>x*scale)));
  assert.equal(objects.length,1);
  return objects[0];
}
test("same indexed hull rotates around the floor and scales without another mesh",()=>{
  const a=context.studioBodyPreview(fixture());
  const corners=[[3,3],[8,3],[16,8],[3,16]];
  for(let q=0;q<4;q++) {
    const b=buffers();
    a.draw(b,cam,instance(a,q));
    const [x,z]=corners[q], i=x+48*z;
    assert.equal(b.owners[i],9);
    assert.ok(Math.abs(b.depth[i]-4)<.001);
    assert.ok(b.pixels[4*i+3]===255);
    assert.equal(b.owners.filter(x=>x===9).length,64);
  }
  const b=buffers();
  a.draw(b,cam,instance(a,0,2));
  assert.equal(b.owners.filter(x=>x===9).length,256);
  assert.ok(Math.abs(b.depth[3*48+3]-7)<.001);
  assert.equal(a.place([],{id:"ranger",variant:"kinetic",scale:1},0,[0,0,0],[1,1,1]),false);
});
test("upstream depth wins, shadows use the same faces and only team flags tint",()=>{
  const a=context.studioBodyPreview(fixture(1));
  const b=buffers(), point=3*48+3;
  b.depth[point]=9;b.owners[point]=5;
  a.draw(b,cam,instance(a));
  assert.equal(b.owners[point],5);
  const shadow=buffers();
  a.draw(shadow,cam,instance(a),true);
  assert.ok(shadow.depth[point]>0 && shadow.owners[point]===-1);
  const red=buffers();
  a.draw(red,cam,instance(a,0,1,false));
  assert.ok(red.pixels[(point+1)*4]>b.pixels[(point+1)*4]);
  assert.ok(red.pixels[(point+1)*4+2]<b.pixels[(point+1)*4+2]);
  const veil=context.studioBodyPreview(fixture(2));
  const c=buffers(),obj=instance(veil);
  veil.draw(c,cam,obj,false,true);
  assert.equal(c.owners[point],-1);
  assert.equal(c.depth[point],-Infinity);
  assert.ok(c.pixels[4*point+3]>0);
});
test("large streams stay indexed, stop on bad deltas and do no eager work",()=>{
  const many=context.studioBodyPreview(fixture(0,130000));
  const b=buffers(),obj=instance(many);
  obj.size=[2,2,2];
  many.draw(b,cam,obj);
  assert.equal(b.owners[2*48+2],9);
  const bad=fixture();
  bad.meshes.a.indices="AAAAAQ==";
  const api=context.studioBodyPreview(bad), instance1=instance(api);
  assert.throws(()=>api.draw(b,cam,instance1),/trailing/);
});
test("viewport retains volume mode and the placement id",()=>{
  const layout={model:()=>({size:[16,6,8],boxes:[[0,0,0,16,6,8,"Plate"]]}),ground:()=>80};
  const vp=context.studioViewport(layout,{palette:{Plate:"#ffffff"},bodies:fixture()});
  const list=[{id:"ranger",variant:"default",scale:1,yaw:0,at:[3,2]}];
  const art=vp.bake(list,true,null,true);
  assert.equal(art.objects.length,1);
  assert.equal(art.objects[0].index,0);
  assert.ok(art.objects[0].body);
  const raw=vp.bake(list,true,null,false);
  assert.equal(raw.objects[0].w,16);
  assert.equal(raw.objects[0].body,undefined);
});

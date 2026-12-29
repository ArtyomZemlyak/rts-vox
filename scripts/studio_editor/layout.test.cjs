/* node scripts/studio_editor/layout.test.cjs out/Voxel-Studio.html */
"use strict";
const assert = require("node:assert/strict");
const fs = require("node:fs");
const layout = require("./layout.js");
global.studioBodyPreview = require("./body_preview.js");
const viewport = require("./viewport.js");

const html=fs.readFileSync(process.argv[2],"utf8");
const data=JSON.parse(html.split('<script type="application/json" id="bundle">')[1].split("</script>")[0]);
const L=layout(data), V=viewport(L,data);
const recipes=require("./recipes.js")(data,layout,require("node:crypto").webcrypto);
const summary={};
for(const [key,plan] of Object.entries(data.scenes)) {
  const {L:active,list,map}=recipes.manual(plan);
  const raw=active.write(list,map);
  const saved=recipes.manual(JSON.parse(raw));
  assert.equal(raw,saved.L.write(saved.list,saved.map));
  summary[key]=L.budget(list);
}

for(const card of data.items) for(const shape of card.models) {
  const p={...L.initial(card.id),scale:shape.scale,variant:shape.variant,at:[32,32]};
  assert.equal(L.check([p]),"");
  const [w,h,d]=shape.size;
  for(const yaw of [0,1,2,3]) {
    const q={...p,yaw}, m=L.model(q);
    assert.deepEqual(m.size,yaw%2?[d,h,w]:[w,h,d]);
    for(const b of m.boxes) for(let i=0;i<3;i++)
      assert.ok(0<=b[i] && b[i]<b[i+3] && b[i+3]<=m.size[i]);
    const at=[L.hi-m.size[0],L.hi-m.size[2]];
    assert.equal(L.check([{...q,at}]),"");
    assert.ok(L.check([{...q,at:[at[0]+1,at[1]]}]));
  }
  const beside=L.fit([p],p);
  assert.ok(beside);
  assert.equal(L.check([p,beside]),"");
  assert.ok(L.check([p,p]));
}
const one=L.place({...L.initial("gantry"),scale:2},[256,256]);
const partial=L.brush(null,L.affected([8,8],[8,8],0),"rock",120);
assert.ok(L.check([one],partial).includes("ровная"));
const lifted=L.brush(partial,L.affected([4,8],[10,8],2),"sand",120);
assert.equal(L.check([one],lifted),"");
assert.equal(L.ground(partial,256,256),120);
assert.equal(partial[8][8][1],"rock");
assert.equal(L.ground(lifted,0,0),80);
assert.equal(L.affected([0,0],[15,15],0).size,16);
assert.equal(L.affected([0,0],[0,0],2).size,9);
assert.equal(L.check([L.fit([],one,[256,256],0,partial)],partial),"");
for(const patches of [{id:"missing"},{yaw:-1},{yaw:true},{at:[100]},{at:[12.5,80]},
    {allied:false},{scale:0},{variant:null},{repeat:[2,2]}])
  assert.throws(()=>L.read({schema:"studio-plan/1",placements:[{...one,...patches}]}));
for(const opts of [{version:2},{scatter:[]},{terrain:null},{terrain:{cell:32,cells:[]}}, {schema:"other"}])
  assert.throws(()=>L.read({schema:"studio-plan/1",placements:[one],...opts}));
const body={...L.initial("eclipse"),at:[64,64],allied:false};
assert.equal(L.read(JSON.parse(L.write([body])))[0].allied,false);
assert.deepEqual(L.budget([body]),{count:1,blocks:0,bodies:0});
assert.equal(L.budget([L.initial("ranger")]).bodies,1);

function canvas(w=256,h=192){
  const noop=()=>{};
  const ctx={clearRect:noop,beginPath:noop,lineTo:noop,moveTo:noop,closePath:noop,fill:noop,
    stroke:noop,save:noop,restore:noop,transform:noop,drawImage:noop,putImageData:noop,
    createImageData:(w,h)=>({data:new Uint8ClampedArray(4*w*h)})};
  return {width:w,height:h,getContext:()=>ctx};
}
global.document={createElement:()=>canvas()};
const scene=V.bake([one],true,lifted);
for(const plan of [false,true]) {
  const target=canvas();
  const view=V.fitView(scene.extent,target.width,target.height,plan);
  const {cam,owners}=V.render(target,scene,view,{grid:0});
  assert.ok(owners.includes(0));
  assert.ok(owners.includes(-2));
  for(const [a,b,c] of [[32,0,32],[90,32,184],[480,10,480]]) {
    const [i,j]=cam.project(a,b,c),[x,z]=cam.plane(i,j,b);
    assert.ok(Math.abs(x-a)+Math.abs(z-c)<1e-7);
  }
}
for(const id of ["crag","pine","bank","windfall","jetty","breakwater","erratic",
                 "cistern","gantry","conduit","pallet","hangar","relay","tower","wall",
                 "gate","corner","bridge","platform","signal","buffer","hopper"]) {
  const sample=V.bake([{...L.initial(id),at:[100,100]}],true);
  assert.ok(sample.objects.some(m=>m.points));
  V.thumbnail(canvas(),L.initial(id));
}
async function testRecipes() {
  const kit=await recipes.expand(data.groveRecipe);
  assert.deepEqual(kit.list,recipes.manual(data.scenes.grove).list);
  const road=L.initial("pine");
  assert.ok(kit.L.check([{...road,at:[231,128]}],kit.map).includes("Резерв"));
  const frozen=JSON.parse(kit.L.write(kit.list,kit.map));
  assert.deepEqual(frozen.reserved,data.groveRecipe.reserved);
  assert.deepEqual(frozen.focus,data.groveRecipe.focus);
  assert.equal(frozen.seed,data.groveRecipe.seed);
  assert.deepEqual((await recipes.expand(frozen)).list,kit.list);
  for(const patch of [{seed:-1},{seed:"7"},{focus:[10,241]},{reserved:[[32,30,30,60]]},
    {placements:[{...kit.list[0],repeat:[25,1]}]},{scatter:[null]},{terrain:{cell:32,cells:[]}}])
    await assert.rejects(recipes.expand({...frozen,...patch}));
  const records=[];
  for(const type of ["grove","quarry","spur","empty"]) for(const side of [512,1024,2048]) {
    const raw=recipes.landscape(type,431,side,18);
    const {list,map,L:space}=await recipes.expand(raw);
    assert.equal(space.side,side);
    assert.equal(list.length,type==="empty"?0:18);
    assert.equal(space.check(list,map),"");
    const fixed=JSON.parse(space.write(list,map));
    assert.deepEqual((await recipes.expand(fixed)).list,list);
    if(type==="grove" && side===512)
      assert.notDeepEqual((await recipes.expand(recipes.landscape(type,432,side,18))).list,list);
    records.push({type,side,raw,fixed});
  }
  const projection=V.bake([],false,partial);
  const target=canvas();
  const view=V.fitView(projection.extent,target.width,target.height,false);
  const {cam,owners}=V.render(target,projection,view,{grid:0});
  const [i,j]=cam.project(270,120-projection.base,270);
  const [x,z]=V.terrainPoint(projection,cam,i,j);
  assert.ok(Math.abs(x-270)+Math.abs(z-270)<1e-5);
  assert.equal(V.render(target,projection,view,{grid:0}).owners,owners);
  if(process.argv[3]) fs.writeFileSync(process.argv[3],JSON.stringify(records),{flag:"wx"});
  console.log("Validated 12 procedural layouts, repeated modules, hash draws, reserved lane and height picking");
}
console.log("Validated sizes, rotations, limits, ground, identities and picking",summary);
testRecipes().catch(err=>{console.error(err);process.exitCode=1;});

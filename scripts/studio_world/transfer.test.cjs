"use strict";
const assert=require("node:assert/strict");
const test=require("node:test");
const {webcrypto}=require("node:crypto");
const {history}=require("./ui.js");
const {resolve,unpack}=require("./bridge.js");
const {read,prepare}=require("./transfer.js");

function open(p,input) {
  let state;
  const log=history(p,{set(commands,check){
    const next=resolve(p,input,commands);
    check?.(next);
    state=next;
  }});
  return {log,get state(){return state;}};
}

function fixture() {
  const m={name:"Проход",size:[33,28,12],family:"wall",
    items:[[0,0,0,4,24,12,2,"arc_c_foot_q0"],[29,0,0,33,24,12,2,"arc_c_foot_q0"],
           [0,24,0,33,28,12,2,"arc_c_cap_q0"]]};
  const shape={variant:"default",scale:1,size:m.size,step:[33,12],blockCount:3};
  const p={size:[512,384,512],origin:[0,0],cell:8,cols:64,rows:64,level:80,
    interpolated:false,materials:[{id:0}],blockBudget:6,waterBudget:64,source:"a".repeat(64),
    models:{studio_gate:m},workshop:[
      {id:"gate",title:m.name,type:"object",models:[shape]},
      {id:"truck",title:"Машина",type:"unit",models:[shape]}]};
  const input={base:new Int32Array(4096).fill(80),materials:new Uint8Array(4096),
    protected:new Uint8Array(4096),water:[],blocks:[]};
  const plan={schema:"studio-plan/1",placements:[{id:"gate",yaw:1,at:[64,64],repeat:[1,2]}]};
  return {p,input,plan};
}

test("one commit, one undo, then independent move and removal including a self-overlap",async()=>{
  const {p,input,plan}=fixture();
  const source=await read(p,JSON.stringify(plan));
  const {log}=open(p,input);
  const group=prepare(p,source,[128,128]);
  log.transfer(group);
  assert.deepEqual(log.current.map(c=>[c.x,c.z,c.yaw]),[[134,144,1],[134,177,1]]);
  assert.ok(group.focus.every(Number.isFinite));
  log.undo();
  assert.equal(log.current.length,0);
  assert.equal(log.dirty,false);
  log.redo();
  const other=log.current[1];
  assert.throws(()=>log.movePlace(0,134,177),/занято/);
  log.movePlace(0,137,144);
  assert.equal(log.current[1],other);
  log.remove(0);
  assert.deepEqual(log.current,[other]);
  log.undo();
  assert.equal(log.current[0].x,137);
});

test("bad clearance, protected cell or last blocked object leaves current view and redo intact",async()=>{
  const {p,input,plan}=fixture();
  const source=await read(p,JSON.stringify(plan));
  const session=open(p,input), log=session.log;
  log.transfer(prepare(p,source,[64,64],0));
  log.undo();
  const saved=session.state, current=log.current;
  // 8 dm bump in the hole of the second portal, away from both columns.
  input.base[22*64+16]+=8;
  assert.throws(()=>log.transfer(prepare(p,source,[128,128])),/проёмы/);
  input.base[22*64+16]-=8;
  input.protected[22*64+16]=1;
  assert.throws(()=>log.transfer(prepare(p,source,[128,128])),/№2.*защищ/);
  input.protected[22*64+16]=0;
  p.blockBudget=5;
  assert.throws(()=>log.transfer(prepare(p,source,[128,128])),/№2.*блоков/);
  assert.equal(log.current,current);
  assert.equal(session.state,saved);
  assert.equal(log.canRedo,true);
  assert.equal(log.dirty,false);
});

test("mixed file requires consent, single object gets its own anchor, incompatible catalogue fails",async()=>{
  const {p,plan}=fixture();
  plan.placements.push({id:"truck",at:[256,256]});
  const text=JSON.stringify(plan);
  const source=await read(p,text);
  assert.deepEqual(source.omitted,["Машина"]);
  assert.throws(()=>prepare(p,source,[64,64],1),/пропуск/);
  assert.deepEqual(prepare(p,source,[64,64],1,true).commands,[
    {kind:"place",model:"studio_gate",x:70,z:80,yaw:1,scale:1}]);
  assert.throws(()=>prepare(p,source,[504,60],1,true),/край/);
  p.models.studio_gate.size=[33,28,11];
  await assert.rejects(read(p,text),/каталога/);
  await assert.rejects(read(p,'{"schema":"studio-world/1"}'),/Ctrl/);
});

test("a moving preview ignores only itself at full block budget",async()=>{
  const {p,input,plan}=fixture();
  const {commands}=prepare(p,await read(p,JSON.stringify(plan)),[128,128]);
  const state=resolve(p,input,commands);
  assert.equal(state.previewSite({...commands[0],moving:0,x:136}).length,3);
  assert.throws(()=>state.previewSite({...commands[1],moving:0}),/занято/);
  assert.throws(()=>state.previewSite({...commands[0],x:190}),/блоков/);
});

if(process.argv.includes("--vectors")) {
  const {project,cases}=JSON.parse(require("node:fs").readFileSync(0,"utf8"));
  for(const [key,item] of Object.entries(project.layoutExamples)) test("offline · "+key,async()=>{
    const source=await read(project,item.raw,webcrypto);
    assert.ok(source.objects.length>0);
    if(source.omitted.length) assert.throws(()=>prepare(project,source,[112,80],0),/пропуск/);
    for(const [i,object] of source.objects.entries()) {
      const {commands}=prepare(project,source,[112,80],i,true);
      assert.equal(commands.length,1);
      assert.equal(commands[0].model,object.model);
      assert.equal(commands[0].yaw,object.yaw);
      assert.equal(commands[0].scale,object.scale);
    }
  });
  for(const item of cases) test("CLI parity · "+item.name,async()=>{
    const session=open(project,unpack(project));
    const fromFile=await read(project,JSON.stringify(item.layout),webcrypto);
    const source=item.name==="depot" ? await read(project,project.layoutExamples.depot.raw,webcrypto) : fromFile;
    assert.deepEqual(source,fromFile);
    session.log.transfer(prepare(project,source,item.at,-1,item.objectsOnly));
    assert.deepEqual(session.log.plan(),item.plan);
    assert.deepEqual(session.state.blocks,item.rows);
  });
}
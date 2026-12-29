/* node --test scripts/studio_world/sites.test.cjs
 * python -B scripts/test_studio_sites.py --vectors | node scripts/studio_world/sites.test.cjs --vectors */
"use strict";
const assert=require("node:assert/strict");
const {test}=require("node:test");
const {apply,prepare,stamp}=require("./sites.js");
const {sampler}=require("./land.js");

const plate={family:"building",size:[9,9,6],items:[
  [0,-2,0,9,0,6,2,"deck"],[1,0,1,8,7,6,3,"arc_wall_q3"],[2,0,1,4,5,6,0,null]
]};
const tree={family:"tree",size:[20,42,20],items:[
  [8,0,8,12,14,12,5,"pine"],[0,14,0,20,30,20,4,"pine"],
  [2,30,2,18,38,18,4,"pine"],[5,38,5,15,42,15,4,"pine"]
]};
const cmd={kind:"place",model:"plate",x:100,z:110,yaw:1,scale:2};
const forest={kind:"forest",model:"tree",points:[[90,130],[280,160]],strength:100,radius:54};

function setup() {
  const n=32*32;
  return [{base:new Int32Array(n).fill(90),materials:new Uint8Array(n).fill(7),protected:new Uint8Array(n)},
          {models:{plate,tree},size:[527,420,531],origin:[15,19],cell:16,cols:32,rows:32,
           interpolated:true,relief:[],blockBudget:384}];
}

test("ghost matches placement and consumes no budget, including on protected or occupied sites",()=>{
  const [s,p]=setup();
  p.blockBudget=plate.items.length;
  const ground=prepare(s,p,[]);
  const rows=apply(s,p,[cmd]).map(a=>[...a.slice(0,-1),-1]);
  for(let i=0;i<3;i++) assert.deepEqual(ground.preview(cmd),rows);
  assert.deepEqual(ground.blocks,[]);
  const full=prepare(s,p,[cmd]);
  assert.throws(()=>full.preview(cmd),/занято/);
  assert.throws(()=>full.preview({...cmd,x:146}),/блоков/);
  assert.equal(full.blocks.length,p.blockBudget);
  s.protected[5*32+5]=1;
  assert.throws(()=>prepare(s,p,[]).preview(cmd),/защищ/);
});

test("centre follows scale and yaw, buried pad, rotated profile and ordered cut",()=>{
  const [s,p]=setup();
  assert.deepEqual(apply(s,p,[{kind:"smooth"},cmd]),[
    [94,86,101,106,90,119,2,"deck",1],
    [94,90,103,104,104,117,3,"arc_wall_q0",1],
    [94,90,105,104,100,109,0,null,1]
  ]);
  assert.equal(stamp(plate,100,110,90,3)[1][7],"arc_wall_q2");
  assert.equal(plate.items[1][7],"arc_wall_q3");
  assert.throws(()=>apply(s,p,[cmd,cmd]),/№2.*занято/);
  s.protected[5*32+5]=1;
  assert.throws(()=>apply(s,p,[cmd]),/№1.*защищ/);
  s.protected.fill(0);s.base[5*32+5]=94;
  assert.throws(()=>apply(s,p,[cmd]),/выровняйте/);
  s.base.fill(90);
  assert.throws(()=>apply(s,{...p,blockBudget:2},[cmd]),/блоков/);
  assert.throws(()=>apply(s,p,[{...cmd,x:18}]),/границы/);
});

test("coarse mode keeps steps and packed mode interpolates exactly once",()=>{
  const [s,p]=setup();
  s.base[1]=96;
  assert.equal(sampler(s,p)(31,27),93);
  assert.equal(sampler(s,{...p,interpolated:false})(31,27),96);
  assert.equal(sampler(s,p)(14,27),null);
});

test("stable forest, no gaps between tiers, no partial groups at budget overflow",()=>{
  const [s,p]=setup();
  const dense=apply(s,p,[forest]);
  assert.deepEqual(dense,apply(s,p,[{...forest,points:forest.points.slice().reverse()}]));
  assert.ok(dense.length>apply(s,p,[{...forest,strength:8}]).length);
  for(let i=0;i<dense.length;i+=4) {
    assert.equal(dense[i][1],90);
    for(let j=i;j<i+3;j++) assert.equal(dense[j][4],dense[j+1][1]);
  }
  assert.throws(()=>apply(s,{...p,blockBudget:dense.length-1},[forest]),/№1.*блоков/);
});

if(process.argv.includes("--vectors")) {
  const lines=require("node:fs").readFileSync(0,"utf8").trim().split(/\r?\n/);
  assert.equal(lines.length,8,"reference stream incomplete");
  for(const line of lines) {
    const {project,commands,base,locked,expected,name}=JSON.parse(line);
    test("Python / JS "+name,()=>{
      const state={base:Int32Array.from(base),protected:Uint8Array.from(locked),
                   materials:new Uint8Array(base.length).fill(7)};
      if(typeof expected==="string") assert.throws(()=>apply(state,project,commands),{message:expected});
      else assert.deepEqual(apply(state,project,commands),expected);
    });
  }
}

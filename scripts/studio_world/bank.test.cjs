/* node --test scripts/studio_world/bank.test.cjs
 * python -B scripts/test_studio_bank.py --vectors | node scripts/studio_world/bank.test.cjs --vectors */
"use strict";
const {test}=require("node:test");
const assert=require("node:assert/strict");
const {apply}=require("./land.js");
const {history,validCommand}=require("./ui.js");

function setup(p) {
  const n=p.cols*p.rows;
  return {base:new Int32Array(n).fill(80),heights:new Float32Array(n).fill(80),
          materials:new Uint8Array(n).fill(7),grass:new Uint8Array(n),
          protected:new Uint8Array(n),water:[]};
}
const p={size:[704,320,448],origin:[0,0],cell:8,rows:56,cols:88,source:"a".repeat(64),
  materials:[{id:0},{id:6},{id:7},{id:10}],waterBudget:700000,blockBudget:1024};
const ordinary={kind:"river",points:[[109,220],[585,220]],radius:32,level:78,delta:3,
  strength:100,material:0};
const natural={...ordinary,bank:"natural"};

test("only river accepts an explicit natural bank, history keeps the mode",()=>{
  for(const c of [ordinary,natural]) assert.ok(validCommand(c,p));
  for(const change of [{kind:"pond"},{kind:"paint"},{bank:1},{bank:"plain"},
                        {bank:null},{other:true},{radius:7}]) {
    assert.ok(!validCommand({...natural,...change},p));
    assert.throws(()=>apply(setup(p),p,[{...natural,...change}]),/№1/);
  }
  const edits=history(p,{set:list=>apply(setup(p),p,list)});
  edits.add(ordinary);
  const old=edits.plan();
  edits.undo();
  edits.add(natural);
  edits.undo();
  edits.redo();
  assert.deepEqual(edits.plan().commands,[natural]);
  edits.open(old);
  assert.deepEqual(edits.plan().commands,[ordinary]);
});

test("nonuniform straight reach, dry shoulders and repeatable union",()=>{
  const s=apply(setup(p),p,[natural]);
  const path=natural.points.slice().reverse();
  for(const points of [path,natural.points.concat(path)])
    assert.deepEqual(apply(setup(p),p,[{...natural,points}]),s);
  assert.notDeepEqual(apply(setup(p),p,[ordinary]).base,s.base);
  assert.ok(s.materials.includes(6)&&s.materials.includes(10));
  assert.ok(s.base.slice(0,10*p.cols).every(y=>y===80));
  assert.ok(s.base.slice(27*p.cols+14,27*p.cols+73).every(y=>y===75));
  assert.ok(s.water.length>0&&s.water.length<=p.blockBudget);
  const cost=s.water.reduce((sum,[x,y,z,u,v,w])=>sum+(u-x)*(v-y)*(w-z),0);
  assert.ok(cost<=p.waterBudget);
});

test("no partial changes on volume, block, reservation, overlap or boundary failure",()=>{
  for(const fault of ["waterBudget","blockBudget","lock","overlap","edge"]) {
    const s=setup(p),project={...p};
    let ops=[natural];
    if(fault==="lock") s.protected[27*p.cols+30]=1;
    else if(fault==="edge") ops=[{...natural,points:[[0,220],[585,220]]}];
    else if(fault==="overlap") ops=[natural,natural];
    else project[fault]=0;
    const old=structuredClone(s);
    assert.throws(()=>apply(s,project,ops));
    assert.deepEqual(s,old);
  }
});

test("river cannot lose its bed or its rim",()=>{
  for(const level of [1,3,318,319]) assert.throws(()=>apply(setup(p),p,[{...natural,level}]));
});

if(process.argv.includes("--vectors")) {
  const lines=require("node:fs").readFileSync(0,"utf8").trim().split(/\r?\n/);
  assert.equal(lines.length,9,"missing bank vector");
  for(const line of lines) {
    const {project,commands,expected,initial,name}=JSON.parse(line);
    test("Python / JS exact grids and seeded boxes: "+name,()=>{
      const s=setup(project);
      for(const [i,key] of ["base","materials","protected"].entries()) s[key].set(initial[i]);
      apply(s,project,commands);
      for(const k of ["base","materials","heights","grass"]) {
        assert.equal(s[k].length,expected[k].length);
        for(let i=0;i<s[k].length;i++) assert.equal(s[k][i],expected[k][i],k+"["+i+"]");
      }
      assert.deepEqual(s.water,expected.water);
    });
  }
}

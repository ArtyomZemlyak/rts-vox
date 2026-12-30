/* node --test scripts/studio_world/ridge.test.cjs
 * python -B scripts/test_studio_ridge.py --vectors | node scripts/studio_world/ridge.test.cjs --vectors */
"use strict";
const {test}=require("node:test");
const assert=require("node:assert/strict");
const {apply}=require("./land.js");
const {history,validCommand}=require("./ui.js");

function state({rows,cols}) {
  const n=rows*cols;
  return {base:new Int32Array(n).fill(80),heights:new Float32Array(n).fill(80),
          materials:new Uint8Array(n).fill(7),grass:new Uint8Array(n),
          protected:new Uint8Array(n),water:[]};
}

const project={rows:35,cols:63,cell:16,size:[1008,512,560],origin:[0,0],waterBudget:0,blockBudget:0};
const cmd={kind:"ridge",points:[[120,280],[840,280]],radius:167,delta:132,strength:81,level:80};

test("a reversed and retraced stroke keeps the rock fabric and adds height only once",()=>{
  const a=apply(state(project),project,[cmd]);
  const reverse=cmd.points.slice().reverse();
  for(const points of [reverse,[...cmd.points,...reverse]]) {
    assert.deepEqual(apply(state(project),project,[{...cmd,points}]),a);
  }
  assert.ok(a.materials.includes(6));
  assert.ok(a.base.every(v=>v>=80&&v<=212));
  assert.ok(a.base.slice(0,6*63).every(v=>v===80));
  assert.ok(new Set(a.base.slice(17*63+9,17*63+51)).size>6);
  const low=apply(state(project),project,[{...cmd,strength:1}]);
  assert.ok(a.base.some((v,i)=>v<low.base[i]));
});

test("failed input cannot leak the preceding uplift or material assignment",()=>{
  for(const bad of [{delta:0},{strength:0},{material:11}]) {
    const s=state(project);
    assert.throws(()=>apply(s,project,[cmd,{...cmd,...bad}]),/№2/);
    assert.deepEqual(s,state(project));
  }
  const t=state(project);
  t.protected.fill(1);
  const old=t.base.slice();
  apply(t,project,[cmd]);
  assert.deepEqual(t.base,old);
  assert.ok(t.materials.every(v=>v===7));
});

test("height tools meet an existing foundation without cutting its outline",()=>{
  const n=17*project.cols+31;
  const f={...cmd,kind:"flatten",strength:100,level:310};
  const soft={...f,level:138,edge:"soft"},s=state(project);
  s.protected[n]=1;
  apply(s,project,[soft,soft]);
  assert.equal(s.base[n],80);
  assert.ok(s.base[n+1]<=89);
  for(let i=1;i<=8;i++) assert.ok(s.base[n+i]>s.base[n+i-1]);
  assert.equal(s.base[n+8],138);
  assert.ok(s.base[n+project.cols+1]>s.base[n+1]);
  const orig=structuredClone(s);
  for(const bad of [{...soft,kind:"paint"},{...soft,edge:null},{...soft,edge:"hard"}]) {
    assert.throws(()=>apply(s,project,[f,bad]),/№2/);
    assert.deepEqual(s,orig);
  }
  apply(s,project,[f]);
  assert.equal(s.base[n+1],310);
});

test("a 20 m step on a 20 cm grid rolls out without a cliff at the eighth sample",()=>{
  for(const [cols,rows] of [[219,1],[1,219]]) {
    const p={...project,cell:2,cols,rows,size:[cols*2,512,rows*2]};
    const s=state(p);
    s.protected[0]=1;
    apply(s,p,[{...cmd,kind:"flatten",points:[[1,1]],radius:450,strength:100,level:280,edge:"soft"}]);
    assert.equal(s.base[0],80);
    for(let n=1;n<s.base.length;n++) assert.ok(s.base[n]>=s.base[n-1]&&s.base[n]-s.base[n-1]<=2);
    assert.equal(s.base.at(-1),280);
  }
});

test("round-trip and validate both physical mountain profiles",()=>{
  const p={...project,source:"b".repeat(64),materials:[{id:6}]};
  const edits=history(p,{set:list=>apply(state(p),p,list)});
  const base={...cmd,material:6,edge:"soft"};
  edits.add(base);
  const old=edits.plan();
  for(const profile of ["alpine","mesa"]) {
    const next={...base,profile};
    assert.ok(validCommand(next,p));
    edits.add(next);
    edits.undo();
    edits.redo();
    assert.deepEqual(edits.plan().commands,[base,next]);
    edits.open(old);
    assert.deepEqual(edits.plan().commands,[base]);
  }
  for(const data of [{profile:null},{profile:"cone"},{profile:"mesa",kind:"raise"}]) {
    const bad={...base,...data};
    assert.ok(!validCommand(bad,p));
    assert.throws(()=>apply(state(p),p,[bad]),/№1/);
  }
});

if(process.argv.includes("--vectors")) {
  const lines=require("node:fs").readFileSync(0,"utf8").trim().split(/\r?\n/);
  assert.equal(lines.length,21,"incomplete Python fixture stream");
  for(const line of lines) {
    const {project:p,commands,initial,expected}=JSON.parse(line);
    test("packed and visible heights match Python: "+(commands[0].profile||"classic")+" "+p.cols+"x"+p.rows+" at "+p.cell+" dm",()=>{
      const s=state(p);
      [s.base,s.materials,s.protected].forEach((grid,i)=>grid.set(initial[i]));
      apply(s,p,commands);
      for(const [slot,key] of ["base","materials","heights"].entries()) {
        const field=s[key];
        assert.equal(field.length,expected[slot].length);
        for(let i=0;i<field.length;i++) assert.equal(field[i],expected[slot][i],key+"["+i+"]");
      }
      assert.deepEqual(s.water,[]);
      assert.ok(s.grass.every(v=>v===0));
    });
  }
}

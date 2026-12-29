const test=require("node:test");
const assert=require("node:assert/strict");
const {history,validate,validCommand}=require("./ui.js");
const p={size:[453,96,307],cell:5,source:"1".repeat(64),commands:[],
  models:{fir:{family:"tree"},slab:{family:"wall"}},materials:[{id:11}]};
const wall={kind:"place",model:"slab",x:452,z:306,yaw:3,scale:2};
const brush={kind:"raise",points:[[0,1],[352,29]],radius:64,strength:42,level:40,delta:12,material:11};
const plan=(commands)=>({schema:"studio-world/1",source:p.source,commands});
test("bounds and material identifiers follow the project",()=>{
  assert.ok(validCommand(wall,p));
  for(const invalid of [{x:453},{z:307},{yaw:4},{scale:0},{model:"missing"},{model:"__proto__"},{x:1.5},{extra:true}])
    assert.equal(validCommand({...wall,...invalid},p),false);
  for(const k of ["raise","lower","smooth","flatten","paint","pond","river","grass"])
    assert.ok(validCommand({...brush,kind:k},p));
  assert.ok(validCommand({...brush,kind:"forest",model:"fir"},p));
  assert.ok(validCommand({...brush,kind:"grass",strength:0},p));
  for(const bad of [{kind:"forest",model:"slab"},{kind:"river",points:[[1,2]]},
    {kind:"pond",radius:201},{kind:"river",points:[[1,1],[1,1]]},{kind:"erase"},
    {level:96},{level:0},{radius:701},{strength:0},{delta:0},{material:1},
    {points:Array(513).fill([0,0])},{points:[[0,307]]},{points:[[null,2]]}])
    assert.equal(validCommand({...brush,...bad},p),false);
});
test("one stroke, deletion, redo and saved identity survive a rejected renderer update",()=>{
  let visible,fail=false;
  const h=history(p,{set(list){ if(fail) throw Error("budget"); visible=list; }});
  h.add(brush); h.add(wall); h.saved();
  h.remove(0);
  assert.deepEqual(visible,[wall]);
  h.undo();
  assert.equal(h.dirty,false);
  fail=true;
  assert.throws(()=>h.redo(),/budget/);
  assert.throws(()=>h.open(plan([])),/budget/);
  assert.throws(()=>h.remove(1),/budget/);
  assert.equal(h.canRedo,true);
  assert.deepEqual(visible,[brush,wall]);
  fail=false;
  h.redo();
  assert.deepEqual(visible,[wall]);
  h.undo(); h.undo();
  assert.deepEqual(visible,[brush]);
  h.add(brush);
  assert.equal(h.canRedo,false);
  h.open(JSON.parse(JSON.stringify(plan([wall]))));
  assert.equal(h.canUndo,false);
  assert.equal(h.dirty,false);
  assert.deepEqual(h.plan(),plan([wall]));
});
test("foreign and malformed plans cannot replace a valid world",()=>{
  let calls=0;
  const h=history(p,{set(){calls++;}});
  for(const bad of [null,{...plan([]),schema:"studio-world/0"},{...plan([]),source:"2".repeat(64)},
    plan(Array(513).fill(wall)),plan([null]),plan([brush,{kind:"hack"}])])
    assert.throws(()=>h.open(bad));
  assert.equal(calls,1);
  h.open(plan(Array(512).fill(wall)));
  assert.throws(()=>h.add(brush));
  assert.throws(()=>h.remove(-1));
  assert.equal(validate(h.plan(),p).length,512);
  assert.equal(calls,2);
});

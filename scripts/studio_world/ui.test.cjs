const test=require("node:test");
const assert=require("node:assert/strict");
const {history,finishEdit,validate,validCommand,writePlan,readPlan}=require("./ui.js");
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
    {kind:"pond",radius:201},{kind:"river",points:[[1,1],[1,1]]},{kind:"erase"},{kind:"move"},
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
test("safe movement never deletes on click and a completed drag is a single edit",()=>{
  const log=history(p,{set(){}});
  log.add(brush);
  log.transfer({commands:[wall,{...wall,x:310}]});
  const original=log.current, at=[100,120], hit={index:1};
  const move={type:"move",index:1,at};
  const drag={...move,dragged:true,moving:{...wall,x:402,z:301}};
  const erase={...move,type:"erase"};
  for(const [g,q,pt] of [
    [move,hit,at],[move,hit,[105,120]],[move,{index:2},at],
    [{...move,index:0},{index:0},at],[drag,null,[120,120]],
    [{...erase,dragged:true},hit,at],[erase,{index:2},at],[erase,hit,[107,120]]
  ]) finishEdit(log,g,q,pt);
  assert.equal(log.current,original);
  finishEdit(log,drag,{index:2},[120,120]);
  assert.deepEqual(log.plan(),plan([brush,drag.moving,original[2]]));
  assert.equal(log.current[2],original[2]);
  log.undo();
  assert.equal(log.current,original);
  finishEdit(log,move,hit,at);
  assert.equal(log.canRedo,true);
  log.redo();
  finishEdit(log,erase,hit,at);
  assert.deepEqual(log.current,[brush,original[2]]);
  log.undo();
  assert.deepEqual(log.current[1],drag.moving);
  log.undo();
  log.undo();
  assert.deepEqual(log.current,[brush]);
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

function edited() {
  const log=history(p,{set(){}});
  log.add(brush);
  return log;
}

function picker(stream) {
  return {async showSaveFilePicker(options) {
    assert.equal(options.suggestedName,"world-plan.json");
    return {async createWritable(){ return stream; }};
  }};
}

test("only a successful close confirms the selected plan",async()=>{
  const log=edited();
  const calls=[];
  const result=await writePlan(log,picker({
    async write(blob) {
      assert.equal(log.dirty,true);
      assert.deepEqual(JSON.parse(await blob.text()),plan([brush]));
      calls.push("write");
    },
    async close() {
      assert.equal(log.dirty,true);
      calls.push("close");
    }
  }));
  assert.deepEqual(calls,["write","close"]);
  assert.equal(result.state,"saved");
  assert.equal(log.dirty,false);
});

test("a cancelled picker never downloads, failures never confirm",async()=>{
  const log=edited();
  const noDownload=()=>assert.fail("unexpected fallback download");
  const cancel={async showSaveFilePicker(){ throw Object.assign(Error(),{name:"AbortError"}); }};
  assert.equal((await writePlan(log,cancel,noDownload)).state,"cancelled");
  assert.equal(log.dirty,true);
  for (const step of ["write","close"]) {
    const calls=[];
    const stream={
      async write(){ calls.push("write"); },
      async close(){ calls.push("close"); },
      async abort(){ calls.push("abort"); }
    };
    stream[step]=async()=>{ calls.push(step); throw Error("out of space"); };
    await assert.rejects(writePlan(log,picker(stream),noDownload),/out of space/);
    assert.deepEqual(calls,step==="write"?["write","abort"]:["write","close","abort"]);
    assert.equal(log.dirty,true);
  }
});

test("a later edit stays dirty and undo returns to the revision actually written",async()=>{
  const log=edited();
  const pending=writePlan(log,picker({
    async write(blob){ assert.deepEqual(JSON.parse(await blob.text()),plan([brush])); },
    async close(){ assert.equal(log.dirty,true); }
  }));
  log.add(wall);
  assert.equal((await pending).state,"earlier");
  assert.deepEqual(log.current,[brush,wall]);
  assert.equal(log.dirty,true);
  log.undo();
  assert.equal(log.dirty,false);
  log.redo();
  assert.equal(log.dirty,true);
});

test("a delayed close cannot replace the save point of a different document",async()=>{
  const log=edited();
  const pending=writePlan(log,picker({async write(){},async close(){}}));
  log.open(plan([wall]));
  assert.equal((await pending).state,"earlier");
  assert.deepEqual(log.current,[wall]);
  assert.equal(log.dirty,false);
});

test("download alone never confirms, reopening the exact JSON retains undo and redo",async()=>{
  for (const browser of [{},{async showSaveFilePicker(){
    throw Object.assign(Error(),{name:"SecurityError"});
  }}]) {
    const log=edited();
    let blob;
    const result=await writePlan(log,browser,file=>{ blob=file; });
    assert.equal(result.state,"download");
    assert.equal(log.dirty,true);
    const text=await blob.text();
    assert.equal(text,JSON.stringify(plan([brush]))+"\n");
    log.add(wall);
    assert.deepEqual(readPlan(log,p,text),plan([brush]));
    assert.equal(log.dirty,true);
    log.undo();
    assert.equal(readPlan(log,p,text),null);
    assert.equal(log.dirty,false);
    assert.equal(readPlan(log,p,text),null);
    assert.equal(log.canUndo,true);
    assert.equal(log.canRedo,true);
    log.redo();
    assert.equal(log.dirty,true);
  }
});

test("the downloaded plan with Windows text framing preserves undo and redo",()=>{
  const log=edited();
  log.add(wall);
  log.undo();
  const body=JSON.stringify(log.plan());
  assert.equal(readPlan(log,p,"\uFEFF"+body+"\r\n"),null);
  assert.equal(log.dirty,false);
  assert.equal(log.canUndo,true);
  assert.equal(log.canRedo,true);
});

test("untrusted JSON cannot confirm a different or malformed plan",()=>{
  const log=edited(), text=JSON.stringify(log.plan())+"\n";
  for (const raw of ["{",text.replace(p.source,"0".repeat(64)),text.replace('"raise"','"erase"')]) {
    assert.throws(()=>readPlan(log,p,raw));
    assert.equal(log.dirty,true);
  }
  // Both parse to the current values in JS. Neither is the file just sent.
  for (const raw of [text.replace('"level":40','"level":3,"level":40'),
                     text.replace('"level":40','"level":40.0000000000000001')]) {
    assert.notEqual(readPlan(log,p,raw),null);
    assert.equal(log.dirty,true);
  }
  assert.deepEqual(log.current,[brush]);
});

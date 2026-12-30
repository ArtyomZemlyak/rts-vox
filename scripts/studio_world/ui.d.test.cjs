const test=require("node:test");
const assert=require("node:assert/strict");
const fs=require("node:fs"), path=require("node:path");
const {validate,layoutCommand,buildCommand,fordCommand,tankStart,needsUnloadWarning,history,cardText,matches,dims,pathLength,waterEstimate}=require("./ui.js");
const read=name=>fs.readFileSync(path.join(__dirname,name),"utf8");

test("transfer uses the current source, both plans, exact group corner and explicit omission",()=>{
  const layoutSource='--scene "путь/scene.ron" --owners "части 2.json" --base "base.ron"';
  const p={size:[2048,512,1536],layoutSource,layoutTarget:"out/world-layout-next-2.json"};
  const args=["19,2","22.4"];
  const command='python -B scripts/asset-studio.py world import-layout "studio-plan.json" '+layoutSource+
    ' --plan "world-plan.json" --at 192 224 --out "out/world-layout-next-2.json"';
  assert.deepEqual(layoutCommand(p,args),{template:false,text:command});
  assert.equal(layoutCommand(p,args,true).text,command.replace(" --out"," --objects-only --out"));
  assert.ok(layoutCommand(p,args,false,true).error);
  assert.ok(layoutCommand(p,args,false,false,"depot").error);
  const depot={title:"Грузовое депо",raw:"{}"};
  p.layoutExamples={depot,"../depot":depot,broken:{title:"!"}};
  assert.equal(layoutCommand(p,args,false,false,"depot").text,
    command.replace("studio-plan.json","data/asset-studio/library/depot.json"));
  assert.equal(layoutCommand(p,args).text,command);
  for (const key of ["../depot","broken","grove","constructor"])
    assert.ok(layoutCommand(p,args,false,false,key).error);
  for (const values of [["","2"],["-1","2"],["1","0.01"],["1;exit","5"],["204.8","0"],["0","153,6"]])
    assert.ok(layoutCommand(p,values).error,values.join(" "));
  const sample=layoutCommand({size:p.size,layoutTarget:"x;exit"},["0","0"]);
  assert.equal(sample.template,true);
  assert.match(sample.text,/--scene "scene\.ron" --plan "world-plan\.json" --at 0 0 --out "out\/world-layout\.json"$/);
  assert.throws(()=>validate({schema:"studio-plan/1",placements:[]},p),/Перенести из мастерской/);
});

test("ford coordinates use metres, exact dm and separate destinations",()=>{
  const p={size:[2048,256,1536],mapTarget:"out/map-next-2",fordTarget:"out/ford-check-next"};
  const values=["48","72.0","48,0","92,7"];
  assert.equal(fordCommand(p,values).text,
    'python scripts/asset-studio.py world ford "out/map-next-2" --from 480 720 --to 480 927 --out "out/ford-check-next"');
  for (const z of ["","-1","153,6","1e2","72","0.01","5;exit"])
    assert.ok(fordCommand(p,["48","72","48",z]).error,z);
  assert.match(fordCommand({...p,mapTarget:"bad;exit"},values).text,/ford "out\/map"/);
});

test("generated build command keeps the current scene, owners, base and output verbatim",()=>{
  const prefix='python scripts/asset-studio.py world build "';
  const args='" --scene "моя карта/scene.ron" --owners "A & B/kit.json" --base "one.ron" --out "out/map"';
  const p={buildExample:prefix+"__PLAN__"+args};
  assert.deepEqual(buildCommand(p),{text:prefix+"world-plan.json"+args,template:false});
  assert.ok(p.buildExample.includes("__PLAN__"));
  const example='world build __PLAN__ --scene "<img src=bad>.ron"';
  assert.equal(buildCommand({buildExample:example}).text,'world build world-plan.json --scene "<img src=bad>.ron"');
  const js=read("ui.js");
  assert.match(js,/el\("buildCode"\)\.textContent=cli\.text/);
  assert.match(js,/el\("command"\)\.textContent=command/);
  assert.match(js,/el\("verifyCode"\)\.textContent=p\.verifyExample/);
  assert.doesNotMatch(js,/innerHTML|insertAdjacentHTML/);
});

test("exterior choice is independent of the plan, source, spawn and template",()=>{
  const base={source:"a".repeat(64),size:[2048,512,2048],zoneCount:0,canSpawn:true,spawn:[320,224]};
  for (const buildExample of [undefined,'world build "__PLAN__" --scene "долина.ron" --out "out/a"']) {
    const p={...base,buildExample,mountains:"alpine"};
    const tank=tankStart(p), log=history(p,{set(){}});
    const inherited=buildCommand(p);
    assert.equal(inherited.template,!buildExample);
    assert.doesNotMatch(inherited.text,/--mountains/);
    assert.equal(buildCommand(p,tank,"landscape").text,
      inherited.text.replace(" --spawn"," --mountains landscape --spawn"));
    assert.equal(buildCommand({...p,mountainPreset:"alpine"}).text,
      inherited.text.replace(" --spawn"," --mountains alpine --spawn"));
    assert.deepEqual(buildCommand({...p,mountainPreset:"alpine"},tank,""),inherited);
    for (const profile of ["mesa","ALPINE","alpine --out other",["alpine"],null])
      assert.deepEqual(buildCommand(p,tank,profile),inherited);
    assert.equal(needsUnloadWarning(log,tank,null,null,true),true);
    assert.equal(needsUnloadWarning(log,tank,null,null,false),false);
    tank.clear();
    assert.match(buildCommand(p,tank,"alpine").text,/ --mountains alpine --no-spawn$/);
    assert.deepEqual(log.plan(),{schema:"studio-world/1",source:p.source,commands:[]});
    assert.equal(log.dirty,false);
  }
});

test("only supported unzoned maps can pick or clear a player start",()=>{
  const blank={size:[512,512,512],canSpawn:true,zoneCount:0,spawn:[320,224]};
  for(const overrides of [{canSpawn:undefined},{canSpawn:false},{canSpawn:1},{zoneCount:7}]){
    const p={...blank,...overrides};
    const t=tankStart(p);
    t.begin();
    assert.equal(t.enabled,false);
    assert.equal(t.picking,false);
    t.clear();
    t.restore();
    assert.equal(t.changed,false);
    assert.equal(t.options,"");
    assert.doesNotMatch(buildCommand(p).text,/--(?:no-)?spawn/);
  }
  for(const spawn of [[24,128],[32,480]]) {
    const t=tankStart({...blank,spawn},()=>assert.fail("cannot probe an invalid pad"));
    assert.deepEqual(t.at,spawn);
    assert.match(t.issue,/исходный старт/i);
    assert.equal(t.options,"");
    t.clear();
    assert.equal(t.options," --no-spawn");
    t.restore();
    assert.match(t.issue,/исходный старт/i);
  }
  for(const spawn of [["1 --drive",32],["120",32],[32.5,40],[32,480],[32,100,40]]){
    assert.equal(tankStart({...blank,spawn}).options,"");
  }
});

test("terrain picker updates only the copyable build command and cancels cleanly",()=>{
  const p={size:[512,512,512],canSpawn:true,zoneCount:0,spawn:[320,224],
    source:"a".repeat(64),buildExample:'world build "__PLAN__" --scene "out/base map/scene.ron"'};
  const log=history(p,{set(){}});
  const t=tankStart(p);
  const ground={x:32,z:479,ground:true};
  assert.equal(t.accept(ground),false);
  assert.equal(buildCommand(p).text,'world build "world-plan.json" --scene "out/base map/scene.ron" --spawn 320 224');
  t.begin();
  for (const q of [null,{...ground,ground:false},{...ground,x:31},{...ground,z:480}]){
    assert.equal(t.accept(q),false);
    assert.equal(t.picking,true);
  }
  t.cancel();
  assert.equal(t.accept(ground),false);
  assert.deepEqual(t.at,[320,224]);
  t.begin();
  assert.equal(t.accept(ground),true);
  assert.equal(t.picking,false);
  assert.match(buildCommand(p,t).text,/ --spawn 32 479$/);
  t.clear();
  assert.match(buildCommand(p,t).text,/scene\.ron" --no-spawn$/);
  assert.deepEqual(p.spawn,[320,224]);
  assert.deepEqual(log.plan(),{schema:"studio-world/1",source:p.source,commands:[]});
  assert.equal(log.dirty,false);
  assert.equal(tankStart({...p,spawn:undefined}).options,"");
});

test("restore preserves the original CLI even after a pick and explicit --no-spawn",()=>{
  const base={size:[512,512,512],canSpawn:true,zoneCount:0,source:"a".repeat(64),
    buildExample:'world build "__PLAN__" --scene "unchanged/scene.ron" --owners "my kit.json"'};
  for(const spawn of [undefined,[320,224]]) {
    const p={...base,spawn};
    const t=tankStart(p), log=history(p,{set(){}});
    const original=buildCommand(p);
    assert.equal(t.hasOriginal,!!spawn);
    assert.equal(needsUnloadWarning(log,t),false);
    t.begin();
    t.cancel();
    assert.equal(needsUnloadWarning(log,t),false);
    t.begin();
    assert.equal(t.accept({x:252,z:209,ground:true}),true);
    assert.equal(needsUnloadWarning(log,t),true);
    t.begin();
    t.cancel();
    assert.deepEqual(t.at,[252,209]);
    assert.equal(t.changed,true);
    log.saved();
    assert.equal(needsUnloadWarning(log,t),true);
    t.clear();
    assert.equal(t.options," --no-spawn");
    assert.equal(needsUnloadWarning(log,t),true);
    t.restore();
    assert.deepEqual(t.at,spawn);
    assert.deepEqual(buildCommand(p,t),original);
    assert.equal(needsUnloadWarning(log,t),false);
    assert.equal(needsUnloadWarning(log,t,{}),true);
    assert.equal(needsUnloadWarning(log,t,null,{}),true);
    if(spawn) {
      t.begin();
      assert.equal(t.accept({x:spawn[0],z:spawn[1],ground:true}),true);
      assert.equal(t.changed,false);
    }
  }
});

test("restoring a blocked start rechecks the edited ground without changing undo, redo or JSON",()=>{
  const p={size:[512,512,512],canSpawn:true,zoneCount:0,spawn:[320,224],
    source:"a".repeat(64),materials:[{id:11}],models:{shed:{family:"building"}}};
  let visible;
  const log=history(p,{set(list){visible=list;}});
  const t=tankStart(p,(x,z)=>x===320 && z===224 && visible.length ? "Выровняйте площадку" : "");
  const brush={kind:"raise",points:[[320,224]],radius:64,strength:42,level:40,delta:12,material:11};
  const shed={kind:"place",model:"shed",x:175,z:180,yaw:1,scale:1};
  t.begin();
  assert.equal(t.accept({x:134,z:213,ground:true}),true);
  log.add(brush);
  log.add(shed);
  log.undo();
  const current=log.current;
  t.restore();
  assert.match(t.issue,/Выровняйте/);
  assert.equal(t.changed,false);
  assert.equal(log.current,current);
  assert.deepEqual(log.plan(),{schema:"studio-world/1",source:p.source,commands:[brush]});
  assert.ok(log.canUndo && log.canRedo && log.dirty && needsUnloadWarning(log,t));
  log.redo();
  assert.deepEqual(visible,[brush,shed]);
  log.undo(); log.undo();
  assert.equal(t.issue,"");
  assert.equal(needsUnloadWarning(log,t),false);
  t.clear();
  log.open(log.plan());
  assert.equal(t.options," --no-spawn");
  assert.equal(needsUnloadWarning(log,t),true);
});

test("the complete tank pad is checked during picking and again after edits",()=>{
  const {spawnIssue}=require("./bridge.js");
  const p={size:[512,512,512],canSpawn:true,zoneCount:0,spawn:[180,224],
    spawnBounds:[[-8,0,-7],[12,16,7]]};
  const s={heightAt:()=>80,water:[],blocks:[]};
  const t=tankStart(p,(x,z)=>spawnIssue(p,s,x,z));
  const q={x:180,z:224,ground:true};
  assert.equal(t.issue,"");
  // Water five dm from the centre and a one-dm rise at the furthest corner.
  s.water=[[185,80,224,186,81,225,11]];
  t.begin();
  assert.equal(t.accept(q),false);
  assert.match(t.issue,/вода/);
  s.water=[[192,80,224,193,81,225,11]];
  assert.equal(t.issue,"");
  s.heightAt=(x,z)=>x===191&&z===230?81:80;
  assert.equal(t.accept(q),false);
  assert.match(t.issue,/Выровняйте/);
  s.heightAt=()=>80;
  s.blocks=[[172,80,217,173,84,218,5]];
  assert.match(t.issue,/объект/);
  s.blocks=[[172,79,217,173,80,218,0]];
  assert.match(t.issue,/выемка/);
  s.blocks=[];
  assert.equal(t.accept(q),true);
  assert.equal(t.issue,"");
  s.water=[[180,80,224,181,81,225,11]];
  assert.match(t.issue,/вода/);
  assert.deepEqual(t.at,p.spawn);
  t.clear();
  assert.equal(t.issue,"");
  assert.equal(t.options," --no-spawn");
});

test("old exports get a marked template, never a path guessed from the name",()=>{
  for (const buildExample of [undefined,null,false,"",42,"missing placeholder"]) {
    const result=buildCommand({name:"my export",source:"x".repeat(64),buildExample});
    assert.equal(result.template,true);
    assert.match(result.text,/world build "world-plan\.json" --scene "scene\.ron" --out "out\/map"/);
    assert.doesNotMatch(result.text,/my export|xxx|__PLAN__/);
  }
});

test("search accepts unordered Russian keywords, variants, ids and decimal heights",()=>{
  const tree={family:"tree",name:"Сосна · 4,7 м",size:[17,47,19]};
  assert.deepEqual(cardText(tree),["Сосна","4,7 м"]);
  assert.ok(matches("pine_47",tree,"4.7  ДЕРЕВЬЯ сосна"));
  assert.ok(matches("pine_47",tree,"pine_47"));
  assert.ok(!matches("pine_47",tree,"pine_47 берег"));
  const wall={family:"wall",name:"Тир · разделительная стена",size:[25,45,68]};
  assert.deepEqual(cardText(wall),["Разделительная стена","Тир · 4,5 м"]);
  const rock={family:"rock",name:"Скала · с рудой",size:[20,15,36]};
  assert.deepEqual(cardText(rock),["Скала","с рудой"]);
  assert.ok(matches("bank",{name:"Кромка отмёли",family:"bank"},"Отмели"));
});

test("metric dimensions follow all four mounting directions and three scales",()=>{
  for (let k=1;k<=3;k++) for(let turn=0;turn<4;turn++) {
    const m={size:[10,20,30]};
    const expected=turn%2 ? [3*k,2*k,k] : [k,2*k,3*k];
    assert.equal(dims(m,k,turn),expected.join(" × ")+" м");
    assert.deepEqual(m.size,[10,20,30]);
  }
});

test("volume in cubic metres uses one pair of caps, even with intermediate points",()=>{
  assert.equal(pathLength([]),0);
  assert.equal(pathLength([[1,1]]),0);
  const length=pathLength([[0,0],[3,4],[6,8]]);
  assert.equal(length,10);
  assert.ok(Math.abs(waterEstimate(10,10,0)-Math.PI/2)<1e-12);
  assert.ok(Math.abs(waterEstimate(10,10,length)-Math.PI/2-4/3)<1e-12);
});

test("successful transfer activates safe move before camera focus; erase requires a separate choice",()=>{
  const js=read("ui.js"), html=read("index.html");
  const handler=js.slice(js.indexOf("placeLayout.onclick="),js.indexOf("function resetLayout()"));
  assert.match(handler,/log\.transfer\(group\);[\s\S]*?catch\(e\)[\s\S]*?return;[\s\S]*?choose\("edit","move"\);[\s\S]*?bridge\.showGroup/);
  assert.match(js,/\["edit","Правка",\["move","erase"\]\]/);
  assert.match(js,/key==="edit" \? "move" : choices\[key\]/);
  assert.match(js,/key==="KeyM".*choose\("edit","move"\)/);
  assert.match(js,/key==="KeyE".*choose\("edit","erase"\)/);
  assert.match(html,/id="i-move"/);
  assert.match(html,/M \/ 7/);
});

test("all guide buttons and UI references are backed by controls in this shell",()=>{
  const html=read("index.html"), js=read("ui.js");
  const ids=Array.from(html.matchAll(/\bid="([^"]+)"/g),m=>m[1]);
  assert.equal(new Set(ids).size,ids.length);
  for(const m of html.matchAll(/(?:aria-controls="|href="#)([^"]+)"/g))
    assert.ok(ids.includes(m[1]),m[1]);
  for(const m of js.matchAll(/\bel\("([^"]+)"\)/g))
    assert.ok(ids.includes(m[1]) || js.includes('.id="'+m[1]+'"'),m[1]);
  for(const id of ["keysGuide","riverGuide","filesGuide","copyNotice","copyBuild","copyVerify","copyLayout","layoutX","layoutZ","objectsOnly","layoutGuide","layoutExample","layoutItem","chooseLayout","layoutFile","top","restoreTank","tankFeedback","mountains","mountainGuide"])
    assert.ok(ids.includes(id),id);
  assert.match(html,/<button type="button"[^>]*id="restoreTank" hidden>/);
  assert.match(html,/world verify "out\/map"/);
  assert.ok(html.includes("<!--SCRIPTS-->"));
});

test("physical upland follows preview into both commands, independent of the exterior",()=>{
  const p={size:[2048,512,1536],upland:{seed:0},mountainPreset:"alpine"};
  assert.match(buildCommand(p).text,/ --upland 0 --mountains alpine$/);
  assert.match(layoutCommand(p,["19","20"]).text,/ --upland 0 --plan/);
  p.layoutSource='--scene "test.ron"';
  p.buildExample='world build "__PLAN__" --scene "test.ron"';
  p.upland.seed=4294967295;
  assert.match(buildCommand(p).text,/ --upland 4294967295 --mountains alpine$/);
  assert.match(layoutCommand(p,["19","20"]).text,/ --upland 4294967295 --plan/);
  for (const seed of ["2 --out bad",1.1,-1,4294967296,true]) {
    p.upland.seed=seed;
    assert.doesNotMatch(buildCommand(p).text,/upland/);
    assert.doesNotMatch(layoutCommand(p,["19","20"]).text,/upland/);
  }
  delete p.upland;
  p.uplandDisabled=true;
  assert.match(buildCommand(p).text,/ --no-upland --mountains alpine$/);
  assert.match(layoutCommand(p,["19","20"]).text,/ --no-upland --plan/);
});

const test=require("node:test");
const assert=require("node:assert/strict");
const fs=require("node:fs"), path=require("node:path");
const {buildCommand,cardText,matches,dims,pathLength,waterEstimate}=require("./ui.js");
const read=name=>fs.readFileSync(path.join(__dirname,name),"utf8");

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

test("all guide buttons and UI references are backed by controls in this shell",()=>{
  const html=read("index.html"), js=read("ui.js");
  const ids=Array.from(html.matchAll(/\bid="([^"]+)"/g),m=>m[1]);
  assert.equal(new Set(ids).size,ids.length);
  for(const m of html.matchAll(/(?:aria-controls="|href="#)([^"]+)"/g))
    assert.ok(ids.includes(m[1]),m[1]);
  for(const m of js.matchAll(/\bel\("([^"]+)"\)/g))
    assert.ok(ids.includes(m[1]) || js.includes('.id="'+m[1]+'"'),m[1]);
  for(const id of ["keysGuide","riverGuide","filesGuide","copyNotice","copyBuild","copyVerify","top"])
    assert.ok(ids.includes(id),id);
  assert.match(html,/world verify "out\/map"/);
  assert.ok(html.includes("<!--SCRIPTS-->"));
});

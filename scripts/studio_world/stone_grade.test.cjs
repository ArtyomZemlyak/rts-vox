/* python -B scripts/test_studio_stone_grade.py --vectors | node scripts/studio_world/stone_grade.test.cjs --vectors */
"use strict";
const assert=require("node:assert/strict");
const {test}=require("node:test");
const {apply,prepare}=require("./sites.js");

function layers(family="rock",material=6) {
  const feature={family,size:[24,19,10],items:[
    [0,0,0,12,9,10,material,"crag_bed_q0"],
    [1,9,1,11,19,9,material,"crag_cap_q0"],
    [18,0,2,24,4,8,material,"crag_chip_q0"]
  ]};
  const p={origin:[0,0],cols:40,rows:40,size:[160,512,160],cell:4,blockBudget:3,
           models:{feature},relief:[],interpolated:true};
  const s={base:Int32Array.from({length:1600},(_,i)=>60+i%40),materials:new Uint8Array(1600).fill(7),
           protected:new Uint8Array(1600)};
  const cmd={kind:"place",model:"feature",x:80,z:80,scale:1,yaw:0};
  return {p,s,cmd};
}

test("cap stays attached, loose chip follows its own foot, flat catalogue stays immutable",()=>{
  const {s,p,cmd}=layers(),before=JSON.stringify(p.models);
  const [bed,cap,chip]=apply(s,p,[cmd]);
  assert.deepEqual(prepare(s,p,[]).preview(cmd),[bed,cap,chip].map(row=>[...row.slice(0,-1),-1]));
  assert.equal(bed[4],cap[1]);
  assert.equal(chip[4]-chip[1],4);
  assert.ok(chip[1]>bed[1]+2);
  assert.equal(JSON.stringify(p.models),before);
  s.base.fill(80);
  assert.equal(apply(s,p,[cmd])[2][1],80);
});

test("shore concrete and structures retain the strict grade check",()=>{
  for(const [family,mat] of [["bank",2],["industry",6],["wall",6]]) {
    const {s,p,cmd}=layers(family,mat);
    assert.throws(()=>apply(s,p,[cmd]),/№1.*выровняйте/);
  }
});

test("a deep cliff and a protected pond remain prohibited",()=>{
  const {s,p,cmd}=layers();
  s.protected[20*40+20]=1;
  assert.throws(()=>apply(s,p,[cmd]),/защищ/);
  s.protected.fill(0);
  for(let i=0;i<s.base.length;i++) s.base[i]=10+12*(i%40);
  assert.throws(()=>apply(s,p,[cmd]),/выровняйте/);
});

if(process.argv.includes("--vectors")) {
  const lines=require("node:fs").readFileSync(0,"utf8").trim().split(/\r?\n/);
  assert.equal(lines.length,10,"reference stream incomplete");
  for(const [i,line] of lines.entries()) {
    const {project,commands,base,locked,expected,name}=JSON.parse(line);
    test("catalogue Python / JS "+i+" "+name,()=>{
      const state={base:Int32Array.from(base),protected:Uint8Array.from(locked),
                   materials:new Uint8Array(base.length).fill(7)};
      assert.equal(Array.isArray(expected),i<6);
      if(typeof expected==="string") assert.throws(()=>apply(state,project,commands),{message:expected});
      else assert.deepEqual(apply(state,project,commands),expected);
    });
  }
}

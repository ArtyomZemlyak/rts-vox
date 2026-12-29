/* node --test scripts/studio_world/land.test.cjs
 * python -B scripts/test_studio_land_overlap.py --vectors | node scripts/studio_world/land.test.cjs --vectors */
"use strict";
const assert=require("node:assert/strict");
const {test}=require("node:test");
const {apply}=require("./land.js");

function setup(cols=45,rows=39,cell=8) {
  const n=cols*rows;
  const project={size:[cols*cell,512,rows*cell],origin:[0,0],cols,rows,cell,relief:[],
                 blockBudget:384,waterBudget:262144};
  const state={base:new Int32Array(n).fill(102),materials:new Uint8Array(n).fill(7),
    heights:new Float32Array(n).fill(102),grass:new Uint8Array(n),protected:new Uint8Array(n),water:[]};
  return {project,state};
}
const stroke=(kind,points,extra={})=>({kind,points,radius:25,strength:100,level:98,delta:6,material:10,...extra});
const pool=stroke("pond",[[156,156]]);

test("overlapping memory cannot turn grass into terrain or remove protection",()=>{
  const {project:p,state:s}=setup();
  s.grass=s.materials.subarray(0);
  assert.throws(()=>apply(s,p,[stroke("grass",[[68,68]],{strength:0})]),/памяти/);
  assert.ok(s.materials.every(v=>v===7));
});

test("one hit per stroke, four neighbours, grass erasure and brush protection",()=>{
  const {project:p,state:s}=setup(12,9,4);
  s.protected[4*12+4]=1;
  apply(s,p,[stroke("raise",[[2,18],[42,18],[2,18]],{radius:8,strength:50,delta:8}),
    stroke("grass",[[2,18],[42,18]],{radius:5,strength:65}),
    {kind:"place",model:"wall"},{kind:"forest",model:"pine"},
    stroke("grass",[[18,2],[18,30]],{radius:4,strength:0})]);
  assert.equal(s.base[4*12+4],102);
  assert.equal(s.base[4*12+6],106);
  assert.equal(s.base[5*12+6],105);
  assert.equal(s.base[6*12+6],103);
  assert.deepEqual(Array.from(s.grass.slice(48,60)),[65,65,65,255,0,255,65,65,65,65,65,65]);
  s.base.fill(60);s.base[13]=90;
  apply(s,p,[stroke("smooth",[[6,6]],{radius:4,strength:50})]);
  assert.equal(s.base[13],78);
  assert.equal(s.base[12],63);
  assert.equal(s.heights[14],63);
});

test("signed relief belongs to world nodes and rounds half away from zero",()=>{
  const {project:p,state:s}=setup();
  p.origin=[31,23];p.size[0]+=31;p.size[2]+=23;
  p.relief=[-1,1].map((sign,k)=>{
    const data=Buffer.alloc(25);
    data.writeInt8(sign*3,11);data.writeInt8(sign*2,12);
    return {cell:2,size:[5,5],origin:[184+48*k,175],offsets:data.toString("hex")};
  });
  apply(s,p,[]);
  const n=19*p.cols+19;
  assert.equal(s.heights[n],99);
  assert.equal(s.heights[n+6],105);
  apply(s,p,[stroke("flatten",[[187,179],[235,179]],{level:130,radius:9})]);
  assert.equal(s.base[n],133);
  assert.equal(s.base[n+6],127);
  assert.equal(s.heights[n],130);
  assert.equal(s.heights[n+6],130);
});

test("the seeded bed is covered exactly once, with a dry shore and retained original boxes",()=>{
  const {project:p,state:s}=setup(),existing=[4,5,4,8,7,8,11];
  s.water.push(existing);
  p.waterBudget=12000;
  apply(s,p,[pool]);
  assert.equal(s.water[0],existing);
  const added=s.water.slice(1);
  assert.ok(added.length>0&&added.length<=p.blockBudget);
  let cost=0;
  for(let k=0;k<added.length;k++) {
    const [x,y,z,u,v,w,m]=added[k];
    assert.ok(x<u&&z<w&&y<v&&v<=98&&m===11);
    cost+=(u-x)*(v-y)*(w-z);
    for(const [a,b,c,d,e,f] of added.slice(0,k))
      assert.ok(x>=d||a>=u||y>=e||b>=v||z>=f||c>=w);
  }
  assert.ok(cost<=p.waterBudget);
  // Independent scalar bilinear reference at integer voxel positions.
  let wet=0;
  for(let z=96;z<=216;z++) for(let x=96;x<=216;x++) {
    const a=(x-4)/8,b=(z-4)/8,dx=a%1,dz=b%1,i=Math.floor(b)*p.cols+Math.floor(a);
    const y=Math.round((s.base[i]*(1-dx)+s.base[i+1]*dx)*(1-dz)+
                       (s.base[i+p.cols]*(1-dx)+s.base[i+p.cols+1]*dx)*dz);
    if(y>=98) continue;
    wet++;
    let count=0;
    for(const [l,t,r,u,v,w] of added) if(x>=l&&x<u&&z>=r&&z<w) count+=Math.max(0,v-Math.max(y,t));
    assert.equal(count,98-y);
  }
  assert.ok(wet>1000);
  assert.equal(s.base[19*p.cols+19],92);
});

test("a late breach, dry control, bad point, overlap or exhausted budget rolls back",()=>{
  for(const [tail,params,message] of [
    [[stroke("lower",[[156,156],[270,156]],{radius:10,delta:18})],{},/берега/],
    [[stroke("flatten",[[156,156]],{level:120,radius:45})],{},/сухим/],
    [[stroke("paint",[[360,2]])],{},/диапазона/],
    [[pool],{},/пересекаются/],[[],{blockBudget:0},/блоков/],[[],{waterBudget:1},/объём/]
  ]) {
    const {state:s,project:p}=setup();
    assert.throws(()=>apply(s,{...p,...params},[stroke("grass",[[68,68]]),pool,...tail]),message);
    assert.ok(s.base.every(h=>h===102)&&s.materials.every(m=>m===7)&&s.grass.every(g=>g===0));
    assert.deepEqual(s.water,[]);
  }
});

if(process.argv.includes("--vectors")) {
  const text=require("node:fs").readFileSync(0,"utf8").trim();
  assert.ok(text,"pipe the Python reference on stdin");
  const rows=text.split(/\r?\n/);
  assert.equal(rows.length,5,"reference stream incomplete");
  for(const row of rows) {
    const {project:p,initial,commands,expected,name}=JSON.parse(row);
    test("Python / JS "+name,()=>{
      const {state:s}=setup(p.cols,p.rows,p.cell);
      for(const [i,k] of ["base","materials","grass","protected"].entries()) s[k].set(initial[i]);
      apply(s,p,commands);
      for(const k of ["base","heights","materials","grass"]) {
        assert.equal(s[k].length,expected[k].length);
        for(let i=0;i<s[k].length;i++) assert.equal(s[k][i],expected[k][i],k+"["+i+"]");
      }
      assert.deepEqual(s.water,expected.water);
    });
  }
}

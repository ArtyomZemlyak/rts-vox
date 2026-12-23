"use strict";
// Replay the actual cells embedded in a locally published water study. No DOM,
// native fixture or saved simulation cache. Never evaluate code from the page.
const assert=require("node:assert/strict");
const fs=require("node:fs");
const path=require("node:path");
const crypto=require("node:crypto");
const zlib=require("node:zlib");
const {LocalWaves}=require("./water_waves.js");
const hash=bytes=>crypto.createHash("sha256").update(bytes).digest("hex");

function replay(b,id,depth){
  const sim=new LocalWaves(b.nx,b.nz,depth);
  const hits=id==="pair"?[["deep",0],["rim",9]]:[[id,0]];
  let peak=0,tail=0,balance=0,ratio=0,stained=0,foam=0;
  for(let tick=0;tick<120;tick++){
    for(const [where,when] of hits)if(tick===when){
      assert.ok(sim.impact(...b[where]));
    }
    sim.advance();
    let vol=0,land=0,bubbles=0;
    tail=0;
    for(let i=0;i<depth.length;i++){
      const a=sim.eta[i];
      if(!depth[i])assert.equal(a,0);
      assert.ok(depth[i]+a>=0);
      tail=Math.max(tail,Math.abs(a));
      ratio=Math.max(ratio,depth[i]?Math.abs(a)/depth[i]:0);
      vol+=10*a;
      if(sim.stain[i]>.02)++land;
      if(sim.foam[i]>.02)++bubbles;
    }
    stained=Math.max(stained,land);
    foam=Math.max(foam,bubbles);
    peak=Math.max(peak,tail);
    balance=Math.max(balance,Math.abs(vol));
  }
  assert.ok(peak>.005&&ratio<.35&&tail<.001);
  assert.ok(balance<.00001&&stained>0&&foam>0);
  return {basin:b.title,id,substeps:sim.substeps,peak_mm:peak*1000,
    final_mm:tail*1000,balance_litres:balance,max_fraction:ratio,stained,foam};
}

function verify(folder){
  const read=name=>fs.readFileSync(path.join(folder,name),"utf8");
  const source=read("index.html"),meta=JSON.parse(read("water.json"));
  assert.equal(hash(source),meta.page);
  const code=fs.readFileSync(path.join(__dirname,"water_waves.js"),"utf8").replace(/\r\n/g,"\n");
  assert.ok(source.includes(code));
  const fields=/^const data=(\{.+\});$/m.exec(source);
  assert.ok(fields);
  const {basins}=JSON.parse(fields[1]);
  assert.equal(basins.length,5);
  const cases=[];
  let total=0;
  for(const [j,{depth,land,...b}] of basins.entries()){
    assert.deepEqual(b,meta.basins[j]);
    const dm=zlib.inflateSync(Buffer.from(depth,"base64"),{maxOutputLength:b.nx*b.nz});
    assert.equal(dm.length,b.nx*b.nz);
    const litres=dm.reduce((a,x)=>a+x,0);
    assert.equal(litres,b.litres);
    assert.equal(dm.filter(x=>x>0).length,b.wet);
    total+=litres;
    const metres=Float32Array.from(dm,x=>.1*x);
    for(const hit of ["deep","rim","pair"])cases.push(replay(b,hit,metres));
  }
  assert.equal(total,meta.cells);
  return {page:meta.page,water:meta.water,cells:total,cases};
}
if(require.main===module){
  const base=path.join(__dirname,"../out/proving-ground-v2/water");
  console.log(JSON.stringify(verify(process.argv[2]||base),null,2));
}
module.exports={verify,replay};

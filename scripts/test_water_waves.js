"use strict";

const test=require("node:test");
const assert=require("node:assert/strict");
const {LocalWaves}=require("./water_waves.js");

function pool(width,height,d){
  return new LocalWaves(width,height,Array.from({length:width*height},
    (_,i)=>typeof d==="function"?d(i%width,Math.floor(i/width)):d));
}
function peak(a){return a.reduce((p,x)=>Math.max(p,Math.abs(x)),0)}

test("reject malformed fields, dry targets and invalid amplitudes",()=>{
  assert.throws(()=>new LocalWaves(2,2,[1]));
  for(const d of [NaN,-.01,Infinity,27,0])assert.throws(()=>pool(2,2,d));
  const s=pool(10,8,x=>x<7?.1:0);
  for(const [x,z] of [[-1,2],[1,8],[6.5,2],[7,2]])assert.equal(s.impact(x,z),false);
  for(const x of [NaN,-1,3])assert.throws(()=>s.impact(2,2,x));
  s.impact(3,3,0);
  s.advance();
  assert.equal(peak(s.eta)+peak(s.flux)+peak(s.foam)+peak(s.stain),0);
});

test("wet connectivity respects a one-cell levee and row boundaries",()=>{
  const s=pool(13,18,x=>x===5?0:.2);
  assert.equal(s.impact(4,8),true);
  for(let i=0;i<80;i++)s.advance();
  for(let i=0;i<s.depth.length;i++)if(i%13>=5){
    assert.equal(s.eta[i],0);
    assert.equal(s.foam[i],0);
  }
  assert.ok(peak(s.stain)>0);
  assert.ok(peak(s.eta)>0);
  const two=pool(3,2,(x,z)=>(x===2-z*2?.3:0));
  assert.equal(two.flux.length,0);
  two.impact(2,0);
  assert.equal(two.foam[3],0);
});

test("round impulse and exact replay after reset",()=>{
  const s=pool(23,23,.9),at=(x,z)=>s.foam[(z+11)*23+x+11];
  const start=()=>{
    s.impact(11,11);
    assert.equal(at(3,4),at(0,5));
    assert.equal(at(-5,0),at(3,4));
    for(let i=0;i<13;i++)s.advance();
    return [s.eta,s.foam,s.flux,s.stain].map(a=>a.slice());
  };
  const expected=start();
  s.reset();
  assert.equal(s.tick,0);
  assert.deepEqual(start(),expected);
  assert.equal(s.tick,13);
});

test("deep-water arrival scales with the square root of depth",()=>{
  function time(d){
    const s=pool(110,33,d);
    s.impact(30,16);
    for(let i=1;i<=80;i++){
      s.advance();
      if(Math.abs(s.eta[16*110+54])>2e-5)return i;
    }
    throw Error("No wave at 2.4 m");
  }
  const ratio=time(.1)/time(.9);
  // Threshold-based arrival includes the finite footprint of the disturbance.
  assert.ok(ratio>=2.6&&ratio<=3.7, String(ratio));
});

test("fixed shoreline, variable depth, stable decay and volume balance",()=>{
  const s=pool(73,58,(x,z)=>x<2||z<2||x>70||z>55?0:x>36?2.7:.1);
  assert.equal(s.substeps,5);
  s.impact(54,24);
  let high=0;
  for(let it=0;it<240;it++){
    if(it===9)s.impact(4,10);
    s.advance();
    let balance=0;
    for(let i=0;i<s.depth.length;i++){
      balance+=10*s.eta[i]; // litres per 10 by 10 cm column
      if(!s.depth[i])assert.equal(s.eta[i],0);
      assert.ok(s.depth[i]+s.eta[i]>=0);
      assert.ok(s.foam[i]>=0&&s.foam[i]<=1);
    }
    assert.ok(Math.abs(balance)<.00001);
    high=Math.max(high,peak(s.eta));
  }
  assert.ok(high>.01&&high<.1);
  assert.ok(peak(s.eta)<.0002);
  assert.ok(peak(s.stain)>peak(s.foam));
});

"use strict";
const assert=require("node:assert/strict");
const {test}=require("node:test");
const {prepare}=require("./relief_view.js");
const {sample}=require("./view.js");
const decode=s=>Buffer.from(s,"base64");

function fixture({cell=16,origin=[0,0],cols=16,rows=16}={}) {
  const raw=Buffer.alloc(3*32*32),i=16*32+25;
  for(let k=0;k<32*32;k++)raw[3*k]=80;
  // Native checker test at (408,264), beyond the end of the base field.
  raw[i*3]=160; raw[i*3+2]=6;
  const n=cols*rows;
  const p={size:[512,512,512],level:80,origin,cols,rows,cell,
    reliefView:{pitch:16,data:raw.toString("base64")}};
  function state(h) {
    return {heights:new Float32Array(n).fill(h),materials:new Uint8Array(n).fill(7),
      protected:new Uint8Array(n),grass:new Uint8Array(n).fill(35),
      heightAt:(x,z)=>x>=origin[0]&&x<origin[0]+cols*cell&&z>=origin[1]&&z<origin[1]+rows*cell?h:null};
  }
  return {p,state,i};
}
test("fixed relief outside a cropped grid remains visible without extending editing rights",()=>{
  const {p,state,i}=fixture(),a=state(80);
  const layer=prepare(p,a,decode),first=layer.display(a);
  assert.equal(layer.project.cols,32);
  assert.equal(first.heightAt(408,264),160);
  assert.equal(sample(layer.project,first,408,264),160);
  assert.equal(first.protected[i],1);
  assert.equal(first.materials[i],6);
  assert.equal(first.grass[i],0);
  assert.equal(a.heightAt(408,264),null);
  assert.equal(a.heights.length,256);
  assert.equal(p.cols,16);
  const edit=state(97);
  edit.protected[3]=1;
  const next=layer.display(edit);
  assert.equal(next.heightAt(408,264),160);
  assert.equal(next.heightAt(56,8),97);
  assert.equal(next.protected[3],1);
  assert.equal(first.heightAt(56,8),80);
  assert.equal(layer.display(a),first);
});
test("shifted coarse grids retain their brush material, reservations and fine height query",()=>{
  const {p,state}=fixture({cell:64,origin:[64,64],cols:4,rows:4}),a=state(90);
  const layer=prepare(p,a,decode);
  assert.equal(layer.project.cell,16);
  const b=state(103),raw=b.heightAt;
  b.heightAt=(x,z)=>x===123&&z===156?107:raw(x,z);
  const view=layer.display(b);
  assert.equal(view.heightAt(123,156),107);
  assert.equal(view.heightAt(408,264),160);
  assert.equal(view.materials[8*32+8],7);
  assert.equal(view.grass[8*32+8],35);
  assert.equal(view.protected[8*32+8],0);
  assert.equal(view.protected[0],1);
  assert.equal(view.heightAt(-1,0),null);
});
test("only original reservations may contribute a fixed crest on an aligned field",()=>{
  const {p,state,i}=fixture({cols:32,rows:32}),a=state(80),b=state(92);
  a.protected[i]=b.protected[i]=1;
  const layer=prepare(p,a,decode),view=layer.display(b);
  assert.equal(view.heights[i],160);
  assert.equal(view.materials[i],6);
  assert.equal(view.heightAt(120,120),92);
  assert.equal(b.heights[i],92);
  assert.equal(b.materials[i],7);
  const unlocked=prepare(p,state(80),decode);
  assert.equal(unlocked.display(b).heights[i],92);
});
test("old previews use the original grid, invalid new samples fail explicitly",()=>{
  const {p,state}=fixture(),s=state(80);
  for(const reliefView of [undefined,{missing:"checker"},{missing:"grid"}]){
    const src={...p,reliefView},layer=prepare(src,s,decode);
    assert.equal(layer.project,src);
    assert.equal(layer.display(s),s);
  }
  assert.throws(()=>prepare(p,s,()=>Buffer.alloc(10)),/пробы/);
});

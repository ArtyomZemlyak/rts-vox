// Package a verified mycelium-trial recording, without simulating extra ticks.
// node scripts/mycelium-report.cjs out/trial out/Colony.html [out/probe]
'use strict';
const fs = require('node:fs');
const path = require('node:path');
const assert = require('node:assert/strict');
const [folder, out, probe] = process.argv.slice(2);
if (!folder || !out || !/\.html$/i.test(out)) throw Error('Expected trial folder, new HTML file, and optional probe folder');
const read = (base, file) => fs.readFileSync(path.join(base, file), 'utf8');
function rows(dir, kind, header) {
  const lines = read(dir,kind+'.csv').trim().split(/\r?\n/);
  assert.equal(lines.shift(), header);
  return lines.map(l => {
    const cols = l.split(',');
    assert.equal(cols.length, header.split(',').length);
    return cols.map((v,i)=>{
      if (kind==='contacts' && i===2) {
        assert.ok(['Bind','Bore','Seize'].includes(v));
        return v;
      }
      assert.ok(/^-?\d+$/.test(v) && Number.isSafeInteger(+v));
      return +v;
    });
  });
}
const head = 'tick,nodes,live,connected,sources,mined,carried,delivered,lost,stock,contacts,damage,changes';
function record(dir) {
  const ticks = rows(dir,'ticks',head);
  const proof = read(dir,'verified.txt').trim();
  const match = /^ticks=(\d+) nodes=(\d+) mined=(\d+) delivered=(\d+).* hash=([a-f0-9]{16})$/.exec(proof);
  assert.ok(match,'expected completed trial');
  assert.deepEqual(match.slice(1,5).map(Number),[0,1,5,7].map(k=>ticks.at(-1)[k]));
  const frames = ticks.map((tick,t)=>{
    assert.equal(tick[0],t);
    assert.equal(tick[5],tick[6]+tick[7]+tick[8],'conservation at '+t);
    return {tick, edits:[], cargo:[], contacts:[]};
  });
  // Initial positions are immutable. Slot reuse adds only a sparse move
  // on the tick where the physical cell changes, including same-tick reuse.
  const points=[], current=[], box=[Infinity,Infinity,-Infinity,-Infinity];
  function include(x,z) {
    box[0]=Math.min(box[0],x); box[1]=Math.min(box[1],z);
    box[2]=Math.max(box[2],x); box[3]=Math.max(box[3],z);
  }
  for (const [t,id,x,y,z,alive,linked,parent,pulse] of rows(dir,'nodes','tick,id,x,y,z,live,connected,parent,strength')) {
    if (id===points.length) {
      points.push([x,y,z]);
      current.push(points[id]);
      include(x,z);
    } else {
      assert.ok(id>=0 && id<points.length);
      const [u,v,w]=current[id];
      if (x!==u || y!==v || z!==w) {
        assert.notEqual(id,0,'root cannot move');
        current[id]=[x,y,z];
        (frames[t].moves??=[]).push([id,x,y,z]);
        include(x,z);
      }
    }
    frames[t].edits.push([id,alive,linked,parent,Math.floor(pulse/128)]);
  }
  for (const [t,...p] of rows(dir,'cargo','tick,x,y,z,material,mass')) frames[t].cargo.push(p);
  for (const [t,...c] of rows(dir,'contacts','tick,unit,kind,x,y,z,surface,bore,progress,captured,allied,alive,damage')) {
    frames[t].contacts.push(c);
    include(c[2],c[4]);
  }
  const network = [], positions=points.slice();
  for(const f of frames) {
    for (const [id,x,y,z] of f.moves??[]) positions[id]=[x,y,z];
    for (const [id,...state] of f.edits) network[id]=state;
    assert.equal(network.length, f.tick[1]);
    let live=0, connected=0;
    for (let i=0;i<network.length;i++) {
      const [alive,linked,parent]=network[i];
      live+=alive; connected+=linked;
      if (!alive || parent<0) continue;
      const [x,y,z]=positions[i], p=positions[parent];
      // Same neighbourhood as sim-core. A stale parent must never draw
      // a long line to an unrelated branch that inherited its slot.
      if (!network[parent]?.[0] || Math.max(Math.abs(p[0]-x),Math.abs(p[2]-z))!==1 || Math.abs(p[1]-y)>1)
        throw Error('Invalid edge '+i+' -> '+parent+' at tick '+f.tick[0]);
    }
    assert.equal(live, f.tick[2]);
    assert.equal(connected, f.tick[3]);
    assert.equal(f.cargo.reduce((v,row)=>v+row[4],0), f.tick[6]);
    assert.equal(f.contacts.length, f.tick[10]);
  }
  return {frames, points, box, hash:match[5]};
}
const data = record(folder);
if (probe) {
  const p = record(probe);
  const [x,,z]=p.points[0], [u,,v]=p.points.at(-1);
  assert.equal(p.points.length-1, Math.max(Math.abs(u-x),Math.abs(v-z)));
  assert.equal(p.frames.at(-1).tick[5],p.frames.at(-1).tick[7]);
  data.probe=p;
}
const token = '/*MYCELIUM_RECORDING*/null';
const template=read(__dirname,'mycelium-report.html');
assert.equal(template.split(token).length,2);
const html=template.replace(token,()=>JSON.stringify(data).replace(/</g,'\\u003c'));
fs.writeFileSync(out,html,{flag:'wx'});
console.log(data.hash, data.frames.length, data.points.length, Buffer.byteLength(html));

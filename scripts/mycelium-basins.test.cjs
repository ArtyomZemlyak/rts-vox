'use strict';
const test=require('node:test');
const assert=require('node:assert/strict');
const path=require('node:path');
const fs=require('node:fs');
const vm=require('node:vm');
const os=require('node:os');
const {record}=require('./mycelium-basins.cjs');

function fixture(t){
  const dir=fs.mkdtempSync(path.join(os.tmpdir(),'basin-test-'));
  t.after(()=>fs.rmSync(dir,{recursive:true,force:true}));
  function csv(name,...lines){fs.writeFileSync(path.join(dir,name+'.csv'),lines.join('\n')+'\n')}
  fs.writeFileSync(path.join(dir,'verified.txt'),'ticks=3 nodes=3 mined=420 delivered=420 hash=bbbbbbbbbbbbbbbb');
  csv('map','width_dm,depth_dm,ground_dm,ticks_per_second','8,8,2,20');
  csv('terrain','x,y,z','0,2,0','7,2,0','0,2,7','7,2,7');
  csv('ticks','tick,nodes,live,connected,sources,mined,carried,delivered,lost,stock,contacts,damage,changes',
    '0,1,1,1,0,0,0,0,0,0,0,0,0','1,3,3,3,1,0,0,0,0,0,0,0,0',
    '2,3,2,2,0,420,420,0,0,0,0,0,0','3,3,3,3,0,420,0,420,0,420,0,0,0');
  csv('nodes','tick,id,x,y,z,live,connected,parent,strength',
    '0,0,2,2,2,1,1,-1,1','1,1,3,2,2,1,1,0,1','1,2,3,2,3,1,1,0,1',
    '2,1,3,2,2,0,0,-1,1','3,1,1,2,2,1,1,0,1');
  csv('growth','tick,id,x,y,z,parent,r,g,b','0,0,2,2,2,-1,65,225,204',
    '1,1,3,2,2,0,120,190,140','1,2,3,2,3,0,120,190,140','3,1,1,2,2,0,255,175,69');
  csv('cargo','tick,x,y,z,material,mass','2,3,2,3,17,420');
  csv('activity','tick,id,front,source,flow','1,1,1,0,0','1,2,0,1,0',
    '2,1,0,0,0','2,2,0,0,0','3,1,1,0,0','3,2,0,0,1');
  csv('branches','tick,fronts,connected_tips,forks,nonroot_forks,farthest_fork_dm,covered,unassigned_mass',
    '0,0,0,0,0,0,0,0','1,1,2,1,0,0,0,0','2,0,1,0,0,0,1,0','3,1,2,1,0,0,1,0');
  csv('basins','basin,x0,y0,z0,x1,y1,z1,material,initial_cells,first_tick,mined_cells,mined_mass,remaining_cells',
    '0,4,1,3,5,2,4,17,1,2,1,420,0');
  csv('harvest','tick,basin,x,y,z,material,mass','2,0,4,1,3,17,420');
  csv('strands','tick,id,mask,band','0,0,0,0','1,1,9,0','1,2,10,0',
    '2,1,0,0','2,2,8,0','3,1,9,0','3,2,4,1');
  csv('crosslinks','tick,a,b,present','1,1,2,1','2,1,2,0');
  csv('sensed','tick,x,y,z,material,present','1,4,1,3,17,1','2,4,1,3,17,0');
  csv('canopy','tick,scouts,bridges,flow,reinforced,fronts','0,0,0,0,0,0','1,2,1,0,0,1',
    '2,1,0,0,0,0','3,1,0,1,0,1');
  return dir;
}

test('basin replay uses physical bridges, discovery and stock independently',t=>{
  const c=record(fixture(t));
  assert.equal(c.detailed,true);
  const script=fs.readFileSync(path.join(__dirname,'mycelium-basins.cjs'),'utf8');
  const seek=vm.runInNewContext('('+script.slice(script.indexOf('function seek(c,t)'),script.indexOf('function extent(c)'))+')',
    {w:8,put:()=>{},number:String});
  Object.assign(c,{last:-1,metrics:[],bar:{parentElement:{},style:{}}});
  for(const [tick,links,discovered,mined,age,band] of [
    [0,0,null,0,null,null],[1,1,1,0,1,0],[2,0,1,1,1,0],[3,0,1,1,3,1],
    [1,1,1,0,1,0],[0,0,null,0,null,null],[3,0,1,1,3,1]
  ]){
    seek(c,tick);
    assert.deepEqual([c.bridges.size,c.sites[0].found,c.sites[0].n,c.nodes[1]?.age??null,c.nodes[2]?.band??null],
      [links,discovered,mined,age,band]);
  }
});
test('a stale bridge is rejected when an endpoint dies',t=>{
  const dir=fixture(t);
  fs.writeFileSync(path.join(dir,'crosslinks.csv'),'tick,a,b,present\n1,1,2,1\n');
  assert.throws(()=>record(dir),/invalid crossing/);
});
test('crosslinks round-trip in the highest two slots, including removal',t=>{
  const graph = require('./mycelium-graph.cjs'), dir=fixture(t);
  const n=32768, a=n-2, b=n-1;
  const frames=[0,1].map(t=>({a:[t,n,n,n,0]}));
  const points=Array.from({length:n},(_,i)=>[i,1,3,i===0?-1:0,3]);
  const pairs=[[1,b],[2,16383],[16383,16384],[a,b]];
  points[1]=[b,1,4,0,3];
  points[2]=[16383,1,4,0,3];
  // The first two legal edges would collide in the old packing radix.
  assert.equal(16384+b,2*16384+16383);
  const check=graph(dir,frames,(_dir,channel,_schema,emit)=>{
    if(channel==='strands') for(let id=0;id<n;id++)emit([0,id,0,0]);
    if(channel==='crosslinks')for(const [i,j] of pairs){emit([0,i,j,1]);emit([1,i,j,0])}
    if(channel==='canopy'){emit([0,0,pairs.length,0,0,0]);emit([1,0,0,0,0,0])}
  });
  assert.equal(graph.linkWidth(frames),15);
  const codes=pairs.map(([i,j])=>i*n+j);
  assert.deepEqual(frames.map(f=>f.links),[codes,codes.map(x=>-x)]);
  assert.equal(new Set(codes).size,pairs.length);
  assert.deepEqual(codes.map(k=>[k>>>15,k&32767]),pairs);
  for(const f of frames)check(f,points);
  assert.throws(()=>graph(dir,[{}],(_dir,ch,_schema,emit)=>{
    if(ch==='crosslinks')emit([0,b,n,1]);
  }));
});
test('measured columns of a shaped vein must match the actual reserves',t=>{
  const dir=fixture(t),p=path.join(dir,'columns.csv');
  assert.equal(record(dir).columns,null);
  const put=lines=>fs.writeFileSync(p,'basin,x,z,cells\n'+lines+'\n');
  put('0,4,3,1');
  assert.deepEqual(record(dir).columns,[[28,1]]);
  for(const bad of ['0,4,3,1\n0,4,3,1','0,4,3,2','0,4,4,1','0,4,3,0','9,4,3,1']){
    put(bad);
    assert.throws(()=>record(dir),/invalid vein column/);
  }
  put('');
  assert.throws(()=>record(dir));
});
test('source counts must match the recorded shortlist',t=>{
  const dir=fixture(t);
  fs.writeFileSync(path.join(dir,'sensed.csv'),'tick,x,y,z,material,present\n');
  assert.throws(()=>record(dir),/known faces/);
});

test('untagged edges are 14 bit, and incompatible widths fail closed',()=>{
  const {linkWidth}=require('./mycelium-graph.cjs');
  for(const frame of ['a','tick']){
    const old=[{[frame]:[0,16384],canopy:[]}];
    assert.equal(linkWidth(old),14);
    assert.throws(()=>linkWidth([...old,{[frame]:[1,16385]}]),/разрядность/);
    assert.throws(()=>linkWidth([{linkBits:16}]),/разрядность/);
    assert.throws(()=>linkWidth([{linkBits:null}]),/разрядность/);
  }
});

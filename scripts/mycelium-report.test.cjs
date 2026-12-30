// node --test scripts/mycelium-report.test.cjs
// Synthetic CSV fixture tests the report contract, not battle outcomes.
'use strict';
const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const vm = require('node:vm');
const {spawnSync} = require('node:child_process');

function packageTrial(t, badParent=false, core=null, graph=null) {
  const dir=fs.mkdtempSync(path.join(os.tmpdir(),'colony-report-'));
  t.after(()=>fs.rmSync(dir,{recursive:true,force:true}));
  const write=(name,text)=>fs.writeFileSync(path.join(dir,name),text);
  // Slot 1 was a western leaf. Its replacement is 66 cells east on a
  // different branch. The third placement occurs without a visible dead tick.
  const nodes=['tick,id,x,y,z,live,connected,parent,strength',
    '0,0,0,0,0,1,1,-1,0','0,1,-1,0,0,1,1,0,0'];
  for(let i=2;i<=65;i++)nodes.push([0,i,i-1,0,0,1,1,i===2?0:i-1,0].join(','));
  nodes.push('1,1,-1,0,0,0,0,-1,0',
    [2,1,65,0,0,1,1,badParent?0:65,0].join(','),
    '3,1,64,1,1,1,1,65,0');
  write('nodes.csv',nodes.join('\n'));
  write('cargo.csv','tick,x,y,z,material,mass\n');
  write('ticks.csv',['tick,nodes,live,connected,sources,mined,carried,delivered,lost,stock,contacts,damage,changes',
    ...[0,1,2,3,4].map(i=>{
      const n=i===1?65:66;
      return [i,66,n,n,0,0,0,0,0,0,i===3?0:1,0,+(i>=1)].join(',');
    })].join('\n'));
  write('contacts.csv',['tick,unit,kind,x,y,z,surface,bore,progress,captured,allied,alive,damage',
    '0,2,Seize,1,0,0,1,3,63000,0,0,1,0',
    '1,2,Seize,2,0,0,1,3,65535,1,1,1,0',
    '2,2,Seize,3,0,0,1,3,65535,1,1,1,0',
    '4,5,Bind,64,1,1,1,0,0,0,0,1,0'].join('\n'));
  write('verified.txt','ticks=4 nodes=66 mined=0 delivered=0 hash=0000000000000000\n');
  if(core){
    // The bore detaches on the lethal tick. The remaining material is not
    // a proxy for status, and the second mode is a distinct contact.
    write('contacts.csv',['tick,unit,kind,x,y,z,surface,bore,progress,captured,allied,alive,damage',
      '0,2,Bore,1,0,0,1,1,200,0,0,1,0',
      '1,2,Bore,2,0,0,1,2,300,0,0,1,1',
      '2,2,Bore,3,0,0,1,3,65535,0,0,1,2',
      '4,5,Bind,64,1,1,1,0,0,0,0,1,0'].join('\n'));
    write('ticks.csv',['tick,nodes,live,connected,sources,mined,carried,delivered,lost,stock,contacts,damage,changes',
      ...[0,1,2,3,4].map(i=>{
        const n=i===1?65:66;
        return [i,66,n,n,0,0,0,0,0,0,i===3?0:1,Math.min(i,3),0].join(',');
      })].join('\n'));
    const states=['tick,unit,alive,allied,core_cells,core_capacity,removed',
      '0,2,1,0,8,8,0','0,5,1,0,8,8,0','1,2,1,0,7,8,1','2,2,1,0,6,8,2',
      '3,2,0,0,5,8,3','4,2,0,0,5,8,3','4,5,1,0,8,8,0'];
    if(core==='partial')states.pop();
    if(core==='conflict')states[3]='1,2,0,0,7,8,1';
    if(core!=='legacy')write('states.csv',states.join('\n'));
    if(core==='fire')write('fire.csv',['tick,allied_shots,enemy_shots,impacts,active_rounds,live_friends,live_enemies',
      ...[0,1,2,3,4].map(i=>[i,0,0,0,0,0,2].join(','))].join('\n'));
  }
  if(graph){
    write('strands.csv',['tick,id,mask,band','0,0,0,0',
      ...Array.from({length:65},(_,i)=>'0,'+(i+1)+',8,0'),
      '1,1,0,0','2,1,9,0','3,1,4,2','4,1,0,1'].join('\n'));
    write('crosslinks.csv','tick,a,b,present\n3,1,'+(graph==='stale'?2:64)+',1');
    write('sensed.csv','tick,x,y,z,material,present\n');
    if(graph!=='partial')write('canopy.csv',['tick,scouts,bridges,flow,reinforced,fronts',
      '0,65,0,0,0,0','1,64,0,0,0,0','2,65,0,0,0,1',
      '3,64,1,1,1,0','4,64,1,0,0,0'].join('\n'));
  }
  const out=path.join(dir,'report.html');
  const result=spawnSync(process.execPath,[path.join(__dirname,'mycelium-report.cjs'),dir,out],
    {encoding:'utf8',windowsHide:true});
  if(['stale','partial'].includes(graph)){
    assert.notEqual(result.status,0);
    assert.match(result.stderr,/invalid crossing|incomplete graph channels/);
    assert.ok(!fs.existsSync(out));
    return;
  }
  if(['partial','conflict','fire'].includes(core)){
    assert.notEqual(result.status,0);
    assert.match(result.stderr,/missing final vehicle state|vehicle\/contact mismatch|live roster/);
    assert.ok(!fs.existsSync(out));
    return;
  }
  if(badParent){
    assert.notEqual(result.status,0);
    assert.match(result.stderr,/Invalid edge 1 -> 0 at tick 2/);
    assert.ok(!fs.existsSync(out));
    return;
  }
  assert.equal(result.status,0,result.stderr);
  return fs.readFileSync(out,'utf8').split('<script>')[1].split('</script>')[0];
}

// Exercise the embedded viewer itself. Only DOM and drawing calls are stubs.
function viewer(js) {
  const arcs=[],labels=[],elements=new Map(),noop=()=>{};
  const ctx={scale:noop,beginPath:noop,fill:noop,stroke:noop,fillRect:noop,moveTo:noop,lineTo:noop,
    measureText:()=>({width:30}),fillText:s=>labels.push(s),arc:(x,y,r)=>arcs.push([x,y,r])};
  const element=()=>({clientWidth:1000,clientHeight:500,style:{},children:[],
    append(...xs){this.children.push(...xs)},replaceChildren(){this.children=[]},
    setAttribute:noop,getContext:()=>ctx});
  const getElementById=id=>{
    if(!elements.has(id))elements.set(id,element());
    return elements.get(id);
  };
  const sandbox=vm.createContext({document:{getElementById,createElement:element},
    devicePixelRatio:1,addEventListener:noop,cancelAnimationFrame:noop});
  vm.runInContext(js,sandbox,{timeout:2000});
  return tick=>{
    arcs.length=labels.length=0;
    getElementById('seek').oninput({target:{value:tick}});
    const state=vm.runInContext('JSON.stringify([positions[1],net[1][0],data.points[1],data.box,positions.length])',sandbox);
    const rows=getElementById('targets').children;
    const graph=vm.runInContext('JSON.stringify([bits[1]??null,bridges.size])',sandbox);
    return {graph:JSON.parse(graph),counts:getElementById('counts').textContent,detail:getElementById('detail').textContent,
      event:getElementById('state').textContent,core:rows[0]?.children[4].textContent,
      state:JSON.parse(state),markers:labels.filter(s=>s.startsWith('Танк ')),
      x:arcs.find(a=>a[2]===14)?.[0],status:getElementById('units').children[0].children[1].textContent};
  };
}

test('positions follow slot reuse and rewind without changing the initial snapshot',t=>{
  const seek=viewer(packageTrial(t));
  for(const i of [0,1,2,4,2,1,0,3,4,0]){
    const expected=i<2?[-1,0,0]:i===2?[65,0,0]:[64,1,1];
    assert.deepEqual(seek(i).state,[expected,+(i!==1),[-1,0,0],[-1,0,65,1],66]);
  }
});

test('the current contact follows a vehicle and vanishes on detachment',t=>{
  const seek=viewer(packageTrial(t));
  const before=seek(0), first=seek(1), moving=seek(2), gone=seek(3), next=seek(4);
  assert.deepEqual(before.markers,['Танк 3']);
  assert.ok(before.x<first.x && first.x<moving.x);
  assert.equal(moving.status,'Захвачен');
  assert.equal(gone.x,undefined);
  assert.deepEqual(gone.markers,[]);
  assert.match(gone.status,/^Захват · /);
  assert.deepEqual(next.markers,['Танк 6']);
  assert.deepEqual(seek(0),before);
});

test('a stale edge across the map fails closed',t=>packageTrial(t,true));

test('core loss is distinct from death and a finished bore is not a kill',t=>{
  const seek=viewer(packageTrial(t,false,'complete'));
  const first=seek(1);
  assert.equal(first.core,'7 / 8');
  assert.match(first.event,/8 → 7 из 8.+Машина жива/);
  assert.match(first.counts,/Бурение 1.+Погибло 0/);
  assert.match(seek(2).counts,/Целей 1.+Погибло 0/);
  const killed=seek(3);
  assert.equal(killed.status,'Погиб · такт 3');
  assert.equal(killed.core,'5 / 8');
  assert.match(killed.event,/6 → 5 из 8.+Машина погибла/);
  assert.deepEqual(killed.markers,[]);
  assert.match(seek(4).counts,/Целей 2.+Оплетение 1.+Бурение 1.+Погибло 1/);
  assert.deepEqual(seek(1),first);
});

test('old recordings never infer death from a missing contact or duplicate a capture',t=>{
  const detached=viewer(packageTrial(t,false,'legacy'))(3);
  assert.match(detached.detail,/Старая запись/);
  assert.match(detached.counts,/Погибло 0/);
  assert.equal(detached.core,'—');
  assert.match(viewer(packageTrial(t))(2).counts,/Перехват 1.+Захвачено 1/);
});

for(const kind of ['partial','conflict','fire']){
  test('reject inconsistent vehicle observations: '+kind,t=>packageTrial(t,false,kind));
}

test('physical crosslinks, scout flags and traffic bands rewind across reused slots',t=>{
  const seek=viewer(packageTrial(t,false,null,'complete'));
  for(const [tick,bits,links] of [[0,8,0],[1,0,0],[2,9,0],[3,36,1],[4,16,1],[1,0,0],[4,16,1],[0,8,0]]){
    assert.deepEqual(seek(tick).graph,[bits,links]);
  }
});
test('a graph refuses stale long crossings',t=>packageTrial(t,false,null,'stale'));
test('a graph refuses incomplete census files',t=>packageTrial(t,false,null,'partial'));

test('combat viewer also reads untagged 14-bit bridge data',t=>{
  const js=packageTrial(t,false,null,'complete');
  const match=/const run=(.+);/.exec(js);
  const data=JSON.parse(match[1]);
  assert.equal(data.frames[0].linkBits,15);
  delete data.frames[0].linkBits;
  for(const f of data.frames)f.links=f.links.map(v=>{
    const code=Math.abs(v);
    return Math.sign(v)*((code>>>15)*16384+(code&32767));
  });
  const legacy=js.replace(match[0],'const run='+JSON.stringify(data)+';');
  const seek=viewer(legacy);
  assert.equal(seek(3).graph[1],1);
  assert.equal(seek(1).graph[1],0);
  data.frames[0].linkBits=17;
  assert.throws(()=>viewer(js.replace(match[0],'const run='+JSON.stringify(data)+';')),/разрядность/);
});

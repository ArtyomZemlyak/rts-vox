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

function functions(){
  const script=fs.readFileSync(path.join(__dirname,'mycelium-basins.cjs'),'utf8');
  const fn=(a,b)=>vm.runInNewContext('('+script.slice(script.indexOf(a),script.indexOf(b))+')',
    {w:8,put:(el,s)=>{el.text=String(s)},number:String,fraction:{format:String}});
  return {
    sights:fn('function sightings(c)','const observations=cases.map'),
    seek:fn('function seek(c,t)','function extent(c)')
  };
}
function replay(c){
  const {sights,seek}=functions();
  Object.assign(c,{last:-1,observed:sights(c),metrics:[{},{},{},{}],tag:{},progress:{},
    pulse:[{},{},{},{}],bar:{parentElement:{},style:{}}});
  return t=>seek(c,t);
}

test('basin replay uses physical bridges, discovery and stock independently',t=>{
  const c=record(fixture(t)), move=replay(c);
  assert.equal(c.detailed,true);
  for(const [tick,links,discovered,mined,age,band] of [
    [0,0,null,0,null,null],[1,1,1,0,1,0],[2,0,1,1,1,0],[3,0,1,1,3,1],
    [1,1,1,0,1,0],[0,0,null,0,null,null],[3,0,1,1,3,1]
  ]){
    move(tick);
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

test('fronts, births and removals follow the displayed tick, including rewind',t=>{
  const c=record(fixture(t)), move=replay(c);
  for(const [tick,born,retired,searching,flow] of [[0,0,0,0,0],[1,2,0,1,0],[3,1,0,1,1],
      [2,0,1,0,0],[0,0,0,0,0],[2,0,1,0,0],[3,1,0,1,1]]){
    move(tick);
    assert.deepEqual([c.born,c.gone.length/2,c.searching],[born,retired,searching]);
    assert.equal(c.pulse[3].text,'Поток '+flow);
    if(retired)assert.deepEqual(Array.from(c.gone),[3,2]);
  }
  // A live id relocated directly between adjacent snapshots.
  c.f[2].n=[];
  move(0);move(3);
  assert.deepEqual([c.born,...c.gone],[1,3,2]);
});
test('a first harvest does not invent an observation, overlapping faces are ambiguous',t=>{
  const c=record(fixture(t));
  const {sights}=functions();
  assert.equal(sights(c)[0].tick,1);
  const other=c.regions[0].slice();other[0]=1;
  assert.deepEqual(Array.from(sights({...c,regions:[...c.regions,other]})),[null,null]);
  for(const f of c.f)f.sense=[];
  replay(c)(3);
  assert.equal(c.sites[0].found,null);
  assert.equal(c.sites[0].n,1);
  assert.equal(c.tag.text,'Отметок 0 · Добыча 1 / 1');
});
test('the report never substitutes a current default for a missing scent profile',t=>{
  const dir=fixture(t);
  assert.equal(record(dir).scent,null);
  for(const cap of [48,144]){
    const ron=['    colony: Some((', '        reach: 120,', '        growth: Some((',
      '            smell: 12,','            range_limit: '+cap+',','        )),','    )),'];
    fs.writeFileSync(path.join(dir,'source.ron'),ron.join('\r\n'));
    assert.deepEqual(record(dir).scent,[12,Math.min(120,cap)]);
  }
});

// Exercise the actual packaged page without an engine or graphics driver.
async function openReport(t,width=600,height=360,large=false){
  const {main}=require('./mycelium-basins.cjs');
  const input=fixture(t), root=fs.mkdtempSync(path.join(os.tmpdir(),'tiny-map-'));
  t.after(()=>fs.rmSync(root,{recursive:true,force:true}));
  if(large){
    fs.writeFileSync(path.join(input,'map.csv'),'width_dm,depth_dm,ground_dm,ticks_per_second\n1280,1024,2,20\n');
    fs.writeFileSync(path.join(input,'terrain.csv'),'x,y,z\n0,2,0\n1279,2,0\n0,2,1023\n1279,2,1023\n');
  }
  for(const n of [1,3,10]){
    const dir=path.join(root,String(n));
    fs.cpSync(input,dir,{recursive:true});
    for(let id=1;id<n;id++){
      const x=id%4,z=Math.floor(id/4);
      fs.appendFileSync(path.join(dir,'basins.csv'),[id,x,1,z,x+1,2,z+1,18,1,-1,0,0,1].join(',')+'\n');
    }
  }
  const file=path.join(root,'demo.html');
  main([root,file,'3','10','1']);
  const script=fs.readFileSync(file,'utf8').split('<script>')[1].split('</script>')[0];
  const empty=()=>{};
  const ids=new Map(),listeners={};
  let refresh;
  const ctx=new Proxy({getLineDash:()=>[]},{get:(o,k)=>o[k]??empty});
  function element(){
    const inner=new Map();
    return {children:[],clientWidth:width,clientHeight:height,style:{setProperty:empty},classList:{toggle:empty},
      parentElement:{},remove:empty,setAttribute:empty,addEventListener:empty,getContext:()=>ctx,
      click(){this.onclick()},append(...v){this.children.push(...v)},replaceChildren(){this.children=[]},
      querySelector(q){if(!inner.has(q))inner.set(q,element());return inner.get(q)},
      querySelectorAll:()=>[element(),element(),element(),element()]};
  }
  const $=k=>{if(!ids.has(k))ids.set(k,element());return ids.get(k)};
  const buttons=['tree','time','flow'].map(mode=>Object.assign(element(),{dataset:{mode}}));
  const here={hash:'#tick=0&veins=10&mode=time'};
  const sandbox={atob,URLSearchParams,Blob,Response,DecompressionStream,location:here,devicePixelRatio:1,
    Path2D:class{moveTo(){} lineTo(){}},ResizeObserver:class{observe(){}},HTMLSelectElement:class{},
    cancelAnimationFrame:empty,requestAnimationFrame(fn){refresh=fn;return 1},console,
    window:{addEventListener:(name,fn)=>{listeners[name]=fn}},
    document:{getElementById:$,createElement:element,querySelector:$,querySelectorAll:()=>buttons,addEventListener:empty}};
  await vm.runInNewContext(script,sandbox);
  assert.equal($('failure').hidden,true,$('failure').textContent);
  return {$,buttons,listeners,here,empty,refresh:()=>refresh()};
}

test('offline comparison selects counts by hash, steps to real sightings and rewinds',async t=>{
  const {$,listeners,refresh,empty}=await openReport(t);
  assert.deepEqual($('deck').children.map(el=>el.hidden),[true,false,true]);
  assert.equal($('list').children[0].disabled,true);
  assert.match($('tick').href,/tick=0&mode=time&veins=10/);
  $('find').onclick();refresh();
  assert.equal($('slider').value,'1');
  assert.equal($('list').children[0].disabled,false);
  assert.equal($('list').children[1].disabled,true);
  $('event').onclick();refresh();
  assert.equal($('slider').value,'2');
  assert.match($('list').children[0].querySelector('.subtle').textContent,/Находка 0:00,05.+Выемка 0:00,10/);
  $('find').onclick();refresh();
  assert.equal($('slider').value,'1');
  listeners.keydown({code:'Digit3',target:{},preventDefault:empty});refresh();
  assert.deepEqual($('deck').children.map(el=>el.hidden),[true,true,false]);
  assert.match($('tick').href,/veins=1$/);
  listeners.keydown({code:'Escape',target:{},preventDefault:empty});refresh();
  assert.deepEqual($('deck').children.map(el=>el.hidden),[false,false,false]);
});

test('branches focus once, preserve ore framing and explicit overview across modes and ticks',async t=>{
  for(const [width,height] of [[916,310],[1448,640]]){
    const {$,buttons,listeners,here,refresh}=await openReport(t,width,height,true);
    const card=$('deck').children[1];
    const at=()=>new URLSearchParams($('tick').href.slice(1)).get('at');
    const initial=at();
    assert.ok(Math.abs(+initial.split(',')[2]*(height-42)/1024-4)<.001);
    assert.equal(card.querySelector('.locator').hidden,false);
    card.querySelector('.locator canvas').getBoundingClientRect=()=>({left:0,top:0,width,height});
    card.querySelector('.locator').onclick({detail:1,clientX:width/2,clientY:height/2});refresh();
    assert.equal(at(),'640,512,'+initial.split(',')[2]);
    card.querySelector('.detail').click();refresh();
    $('find').onclick();refresh();
    assert.equal(at(),initial);
    $('list').children[0].onclick();refresh();
    const ore=at();
    assert.notEqual(ore,initial);
    for(const button of [buttons[2],buttons[0],buttons[1]]){
      button.click();refresh();
      assert.equal(at(),ore);
    }
    $('event').onclick();refresh();
    assert.equal(at(),ore);
    $('home').onclick();refresh();
    assert.equal(at(),'640,512,1');
    const overview=$('tick').href;
    card.querySelector('.detail').click();refresh();
    assert.equal(at(),initial);
    card.querySelector('.navigator').click();refresh();
    assert.equal(card.querySelector('.locator').hidden,true);
    here.hash=overview;listeners.hashchange();refresh();
    assert.equal(at(),'640,512,1');
    here.hash='#tick=1&veins=10&mode=time&at=520.25,342.5,4.125';
    listeners.hashchange();refresh();
    assert.equal(at(),'520.25,342.5,4.125');
    here.hash='#tick=1&veins=10&mode=time&at=520,342,4';
    listeners.hashchange();refresh();
    assert.equal(at(),'520,342,4');
  }
});

#!/usr/bin/env node
// Package actual mycelium-basins recordings. No engine or simulation in the viewer.
// node scripts/mycelium-basins.cjs out/net30 out/growth.html [1 3 10]
"use strict";
const fs=require("node:fs");
const path=require("node:path");
const assert=require("node:assert/strict");
const {gzipSync}=require("node:zlib");

function read(root,file){return fs.readFileSync(path.join(root,file),"utf8");}
function csv(root,file,heading,visit){
  const lines=read(root,file+".csv");
  const size=heading.split(",").length;
  let start=0,n=0;
  while(start<lines.length){
    let end=lines.indexOf("\n",start);
    if(end<0)end=lines.length;
    const line=lines.slice(start,end).trimEnd();
    start=end+1;
    if(!n++){assert.equal(line,heading,file+" heading");continue;}
    const a=line.split(",");
    if(a.length!==size)throw Error(file+" row "+n);
    for(let i=0;i<a.length;i++){
      const v=Number(a[i]);
      if(!a[i] || !Number.isSafeInteger(v))throw Error(file+" number at row "+n);
      a[i]=v;
    }
    visit(a);
  }
  assert.ok(n,file+" is empty");
}

// Read only explicit settings from the canonical export. A missing profile
// belongs to a particular engine version; today's defaults cannot describe it.
function scentProfile(root){
  if(!fs.existsSync(path.join(root,"source.ron")))return null;
  const text=read(root,"source.ron");
  const body=/^    colony: Some\(\(\r?\n([\s\S]*?)^    \)\),/m.exec(text)?.[1];
  if(!body || /^        surveyed: true,/m.test(body))return null;
  const growth=/^        growth: Some\(\(\r?\n([\s\S]*?)^        \)\),/m.exec(body)?.[1];
  if(!growth)return null;
  const smell=Number(/^            smell: (\d+),/m.exec(growth)?.[1]);
  const limit=Number(/^            range_limit: (\d+),/m.exec(growth)?.[1]);
  const reach=Number(/^        reach: (\d+),/m.exec(body)?.[1]);
  if(![smell,limit,reach].every(v=>Number.isSafeInteger(v) && v>0) || smell>limit)return null;
  return [Math.min(smell,reach),Math.min(limit,reach)];
}

function record(root) {
  const proof=read(root,"verified.txt").trim();
  const done=/^ticks=(\d+) nodes=(\d+) mined=(\d+) delivered=(\d+).* hash=([0-9a-f]{16})$/.exec(proof);
  assert.ok(done,"not a completed recording: "+root);
  const f=[], regions=[];
  let info=null;
  csv(root,"map","width_dm,depth_dm,ground_dm,ticks_per_second",a=>{assert.equal(info,null);info=a;});
  assert.ok(info && info.every(v=>v>0));
  const [w,d]=info;
  const ground={x:[],z:[],y:[]};
  csv(root,"terrain","x,y,z",([x,y,z])=>{
    assert.ok(x>=0 && x<w && z>=0 && z<d && y>=0);
    if(z!==ground.z.at(-1)){
      if(ground.z.length)assert.ok(z>ground.z.at(-1) && ground.y.at(-1).length===ground.x.length);
      ground.z.push(z);
      ground.y.push([]);
    }
    const row=ground.y.at(-1);
    if(ground.z.length===1){
      assert.ok(!ground.x.length || ground.x.at(-1)<x);
      ground.x.push(x);
    }
    assert.equal(x,ground.x[row.length]);
    row.push(y);
  });
  assert.ok(ground.z.length>=2 && ground.x.length>=2 && ground.y.at(-1).length===ground.x.length);
  assert.ok(ground.x[0]===0 && ground.z[0]===0 && ground.x.at(-1)===w-1 && ground.z.at(-1)===d-1);
  csv(root,"ticks","tick,nodes,live,connected,sources,mined,carried,delivered,lost,stock,contacts,damage,changes",a=>{
    assert.equal(a[0],f.length);
    assert.equal(a[5],a[6]+a[7]+a[8],"conservation at "+a[0]);
    f.push({a,n:[],c:[],g:[],r:[],h:[]});
  });
  const tail=f.at(-1).a;
  assert.deepEqual([tail[0],tail[1],tail[5],tail[7]],done.slice(1,5).map(Number));
  assert.ok(tail[0]>0);
  const count=tail[1];
  const old=[];
  csv(root,"nodes","tick,id,x,y,z,live,connected,parent,strength",([t,id,x,y,z,live,link,parent])=>{
    if(!f[t] || id<0 || id>=count || x<0 || z<0 || x>=w || z>=d)throw Error("bad node");
    const prev=old[id], state=live+2*link;
    // Bucketed strength changes do not affect this projection.
    if(prev && prev[0]===x && prev[1]===y && prev[2]===z && prev[3]===parent && prev[4]===state)return;
    old[id]=[x,y,z,parent,state];
    f[t].n.push(id,x,y,z,parent,state);
  });
  csv(root,"growth","tick,id,x,y,z,parent,r,g,b",([t,id,x,y,z,parent,r,g,b])=>{
    f[t].g.push(id,x,y,z,parent);
    f[t].rgb=[r,g,b];
  });
  csv(root,"cargo","tick,x,y,z,material,mass",([t,x,y,z,m,q])=>f[t].c.push(x,y,z,m,q));
  csv(root,"activity","tick,id,front,source,flow",([t,id,a,b,c])=>f[t].r.push(id*8+a+2*b+4*c));
  csv(root,"branches","tick,fronts,connected_tips,forks,nonroot_forks,farthest_fork_dm,covered,unassigned_mass",a=>{
    f[a[0]].b=a;
  });
  csv(root,"basins","basin,x0,y0,z0,x1,y1,z1,material,initial_cells,first_tick,mined_cells,mined_mass,remaining_cells",a=>{
    assert.equal(a[0],regions.length);
    assert.ok(a[1]>=0 && a[3]>=0 && a[4]>a[1] && a[6]>a[3] && a[4]<=w && a[6]<=d && a[5]>a[2]);
    regions.push(a);
  });
  // Older captures store only bounding boxes. New data includes measured
  // columns. Check uniqueness, depth and mass before publishing a silhouette.
  let columns=null;
  if(fs.existsSync(path.join(root,"columns.csv"))){
    columns=regions.map(b=>b[8]>=0?[]:null);
    const seen=regions.map(()=>new Set()), sums=regions.map(()=>0);
    csv(root,"columns","basin,x,z,cells",([id,x,z,cells])=>{
      const b=regions[id],key=x+z*w;
      assert.ok(b && columns[id] && x>=b[1] && x<b[4] && z>=b[3] && z<b[6]
        && cells>0 && cells<=b[5]-b[2] && !seen[id].has(key),"invalid vein column");
      columns[id].push(key,cells);
      sums[id]+=cells;
      seen[id].add(key);
    });
    for(const b of regions)if(columns[b[0]])assert.equal(sums[b[0]],b[8],"vein inventory");
  }
  csv(root,"harvest","tick,basin,x,y,z,material,mass",([t,id,x,y,z,mat,q])=>{
    if(id!==-1){
      const b=regions[id];
      assert.ok(b && x>=b[1]&&x<b[4] && y>=b[2]&&y<b[5] && z>=b[3]&&z<b[6] && mat===b[7]);
    }
    f[t].h.push(id,x,y,z,q);
  });
  const graph=require("./mycelium-graph.cjs")(root,f,csv);
  const current=[],children=new Uint8Array(count),roles=new Uint8Array(count);
  const removed=regions.map(()=>[0,0,-1]);
  let mass=0,unknown=0;
  for (const {a,b,c,g,h,n,r} of f) {
    assert.ok(b && b[0]===a[0]);
    let carry=0;
    for(let i=4;i<c.length;i+=5)carry+=c[i];
    assert.equal(carry,a[6]);
    for(let i=0;i<h.length;i+=5){
      const id=h[i], q=h[i+4];
      if(id===-1)unknown+=q;
      else {
        removed[id][0]++;
        removed[id][1]+=q;
        if(removed[id][2]<0)removed[id][2]=a[0];
      }
      mass+=q;
    }
    assert.equal(unknown,b[7]);
    assert.equal(removed.filter(row=>row[0]>0).length,b[6]);
    assert.equal(mass,a[5]);
    let born=0;
    for(let i=0;i<n.length;i+=6){
      const id=n[i],next=n.slice(i+1,i+6),prev=current[id];
      if((next[4]&1) && (!prev || !(prev[4]&1) || next[0]!==prev[0] || next[1]!==prev[1] || next[2]!==prev[2])){
        assert.deepEqual(g.slice(born,born+5),[id,...next.slice(0,4)]);
        born+=5;
      }
      current[id]=next;
    }
    assert.equal(born,g.length);
    assert.equal(current.length,a[1]);
    for(const change of r)roles[change>>3]=change&7;
    children.fill(0);
    let live=0,connected=0,fronts=0,tips=0,splits=0;
    for(let i=0;i<current.length;i++){
      const [x,y,z,parent,state]=current[i];
      live+=state&1;
      if(state!==3)continue;
      connected++;
      fronts+=roles[i]&1;
      if(i===0){assert.equal(parent,-1);continue;}
      const p=current[parent];
      if(!p || p[4]!==3 || Math.max(Math.abs(p[0]-x),Math.abs(p[2]-z))!==1 || Math.abs(p[1]-y)>1)
        throw Error("disconnected parent at "+a[0]+" / "+i);
      children[parent]++;
    }
    for(let i=0;i<current.length;i++){
      if(children[i]>1)splits++;
      if(i && current[i][4]===3 && children[i]===0)tips++;
    }
    assert.deepEqual([live,connected,fronts,tips,splits,splits-Number(children[0]>1)],
      [a[2],a[3],b[1],b[2],b[3],b[4]],"branch census at "+a[0]);
    graph?.(f[a[0]],current,null,roles);
    g.length=0; // Births have been checked. The sparse node deltas carry them.
  }
  for(const b of regions) assert.deepEqual(removed[b[0]],[b[10],b[11],b[9]]);
  return {f,regions,columns,info,ground,scent:scentProfile(root),hash:done[5],detailed:!!graph};
}

function main(args){
  const [folder,out,...runs]=args;
  if(!folder || !out || !/\.html$/i.test(out) || (runs.length && runs.length!==3))
    throw Error("node scripts/mycelium-basins.cjs <records> <new.html> [1 3 10]");
  const ids=runs.length?runs:["1","3","10"];
  if(!ids.every(s=>/^\d+$/.test(s)) || new Set(ids).size!==3)throw Error("three distinct numeric directories required");
  const cases=ids.map(id=>record(path.join(folder,id)));
  for(let i=1;i<cases.length;i++){
    assert.deepEqual(cases[i].info,cases[0].info,"incompatible map or clock");
    assert.equal(cases[i].f.length,cases[0].f.length,"record all cases for equal duration");
    assert.deepEqual(cases[i].f[0].n.slice(0,4),cases[0].f[0].n.slice(0,4),"different roots");
  }
  const raw=JSON.stringify(cases);
  const payload=gzipSync(raw,{level:6}).toString("base64");
  const html=page.replace("/*APP*/",()=> "("+browser.toString()+")('"+payload+"',"+require("./mycelium-graph.cjs").linkWidth.toString()+");");
  fs.writeFileSync(out,html,{flag:"wx"});
  console.log(out,Buffer.byteLength(html),"bytes",cases.map(c=>c.hash).join(" "));
}


const page='<!doctype html>'+
`<html lang="ru"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; base-uri 'none'; form-action 'none'">
<title>Карта роста · Колония</title>
<style>
*{box-sizing:border-box}
:root{--bg:#efede6;--paper:#fffef9;--ink:#192f2d;--muted:#64736d;--key:#066556;--line:#d7dad0;--light:#e3eee7;--gap:clamp(12px,1.18vw,24px);font:14px/1.38 "Segoe UI",system-ui,sans-serif;font-variant-numeric:tabular-nums;background:var(--bg);color:var(--ink)}
body,h1,h2,h3,p,dl,dd,figure{margin:0}
body{display:flex;flex-direction:column;min-height:100vh;min-height:100dvh}
[hidden]{display:none!important}
button,select,input{font:inherit;color:inherit}
button,select{cursor:pointer;background:transparent;display:inline-flex;align-items:center;justify-content:center;border:1px solid transparent;min-height:34px;line-height:1.1;padding:7px 10px;gap:6px;border-radius:8px;font-weight:550;white-space:nowrap}
button:hover,select:hover{background:#e6ece5}
button:disabled{opacity:.38;cursor:default}
button svg,header svg,.glyph{width:19px;height:19px;fill:none;stroke:currentColor;stroke-width:1.7;stroke-linecap:round;stroke-linejoin:round;flex:none}
button:has(svg:only-child){padding:7px}
button[aria-pressed=true],button.solid{background:var(--key);color:white;box-shadow:0 1px 2px #03443b25}
button.solid:hover{background:#0d7865}
:focus-visible{outline:2px solid var(--key);outline-offset:1px}
canvas:focus{outline-offset:-2px}
header,.row,.legend,.map-title,.switch,.tools,.cluster,.controls,.foot,.metric,.zoom,.side-title{display:flex;align-items:center}
header{padding:14px clamp(14px,2.1vw,48px);gap:14px;border-bottom:1px solid var(--line);background:var(--paper)}
.logo{display:grid;place-items:center;width:43px;height:43px;border-radius:12px;background:var(--key);color:white;flex:none}
.logo svg{width:32px;height:32px;stroke-width:1.4}
h1{font-size:clamp(20px,1.7vw,30px);line-height:1.15;letter-spacing:-.55px;font-weight:680}
h2{font-size:clamp(17px,1.26vw,23px);font-weight:650;line-height:1.1;letter-spacing:-.3px}
h3{font-size:15px;font-weight:640}
#sub{font-size:12px;color:var(--muted);margin-top:3px}
.tools{margin-left:auto;gap:16px}
.switch{gap:2px;border:1px solid var(--line);padding:3px;border-radius:10px;background:#f4f4ef}
.switch button{min-height:30px;padding:6px 14px;border-radius:6px;font-size:13px}
.zoom{gap:2px}
.zoom output{min-width:45px;font-size:12px;text-align:center}
.edge{border-color:var(--line)}
main{display:flex;flex-direction:column;flex:1;gap:var(--gap);padding:var(--gap) clamp(14px,2.1vw,48px)}
#deck{display:grid;grid-template-columns:repeat(3,minmax(0,1fr));flex:1;gap:var(--gap)}
article,.controls{background:var(--paper);border:1px solid var(--line);border-radius:14px;box-shadow:0 3px 8px #34393405,0 1px 2px #34393407;min-width:0}
article{display:flex;flex-direction:column;overflow:hidden;min-height:0}
.map-title{padding:12px 13px 12px 16px;gap:10px;min-height:56px}
.tag{margin-left:auto;font-weight:600;color:var(--key);background:var(--light);font-size:12px;white-space:nowrap;padding:4px 8px;border-radius:6px}
.map-title button{color:#46635a}
.map-title .detail,.map-title .navigator{display:none}
.open .map-title .detail,.open .map-title .navigator{display:inline-flex;font-size:12px}
.open .map-title .navigator[aria-pressed=true]{color:white}
.locator{position:absolute;right:11px;top:10px;width:clamp(136px,12vw,206px);aspect-ratio:1.25;min-height:0;
  background:#f8f5eb;overflow:hidden;box-shadow:0 2px 8px #18392930;border:1px solid #73847a;padding:0}
.locator canvas{cursor:crosshair}
@media(max-width:800px){.open .map-title .navigator,.locator{display:none}}
.content{display:flex;flex:1;min-height:0}
.plot{display:flex;flex-direction:column;flex:1;min-width:0}
figure{position:relative;flex:1;overflow:hidden;min-height:260px;background:#f6f1e4;border-block:1px solid #dedbca}
canvas{display:block;position:absolute;inset:0;width:100%;height:100%;touch-action:none;cursor:grab}
canvas:active{cursor:grabbing}
.bubble{position:absolute;pointer-events:none;background:#153733f2;color:white;border-radius:8px;padding:8px 11px;box-shadow:0 3px 12px #04242324;font-size:12px;white-space:pre-line;line-height:1.55}
.stats{display:grid;grid-template-columns:repeat(4,minmax(0,1fr));padding:15px 16px 12px;gap:8px}
dt,.subtle,.foot{font-size:12px;color:var(--muted)}
dd{margin:3px 0 0;font-size:clamp(16px,1.22vw,23px);font-weight:640;line-height:1.28;letter-spacing:-.4px;white-space:nowrap}
.stats>div:nth-child(4) dd{color:var(--key)}
.metric{gap:12px;padding:0 16px 15px;font-size:12px}
.bar{display:block;position:relative;border-radius:99px;background:#eaece3;overflow:hidden;flex:1;height:6px}
.bar i{display:block;border-radius:99px;height:100%;background:var(--key);width:0}
.metric output{font-weight:620}
.legend{flex-wrap:wrap;justify-content:center;gap:7px 21px;font-size:12px;color:#495d55}
.legend span{display:inline-flex;align-items:center;gap:7px;white-space:nowrap}
.legend i{display:inline-block}
.legend #cargo[aria-pressed]{gap:6px;min-height:24px;padding:3px 8px;border:1px solid #ccd8ce;border-radius:20px;background:var(--paper);color:inherit;box-shadow:none}
.legend #cargo:hover{border-color:var(--key);background:#e4ede5}
.legend #cargo[aria-pressed=false]{color:var(--muted);text-decoration:line-through}
#cargo i{background:#ffca37;border-color:#8b5909}
#cargo[aria-pressed=false] i{background:transparent;border-color:var(--muted)}
.swatch{width:12px;height:10px;border:1px solid #192f2d40;border-radius:3px}
.circle{width:10px;height:10px;border:2px solid #096858;border-radius:100%;background:var(--paper)}
.line{width:23px;height:4px;border-radius:2px;background:#075c51}
#side{display:none;flex-direction:column;width:clamp(272px,24vw,390px);border-left:1px solid var(--line);min-height:0;padding:0 16px}
.side-title{gap:10px;padding:12px 0;justify-content:space-between}
#list{overflow:auto;flex:1 1 0;min-height:0;scrollbar-width:thin}
#list button{width:100%;padding:9px 6px;display:grid;grid-template-columns:22px 1fr auto;gap:5px 8px;text-align:left;white-space:normal;border-radius:6px;font-size:13px}
#list .num{text-align:center;font-size:12px;font-weight:650;border-radius:50%;width:21px;height:21px;line-height:21px;color:white}
#list .subtle{grid-column:2/-1;font-size:11.5px;font-weight:400}
#list .bar{grid-column:2/-1;height:4px}
#sideNote{margin-block:10px;line-height:1.6;white-space:pre-line}
#deck.open{display:flex}
.open article{flex:1}
.open #side{display:flex}
.open .stats{gap:clamp(5px,1vw,22px)}
.controls{gap:14px;padding:13px 17px}
.cluster{gap:2px;flex:none}
#play{height:42px;width:42px;border-radius:50%;margin:0 4px}
#play svg{width:20px;height:20px;fill:currentColor;stroke-width:1}
.clock{display:flex;flex-direction:column;gap:2px}
.clock strong{white-space:nowrap;font-size:15px;font-weight:670;letter-spacing:-.2px}
.pulse{padding:0 16px 8px;display:flex;flex-wrap:wrap;justify-content:space-between;gap:4px 8px;font-size:12px;color:var(--muted)}
.pulse .gain{color:#096858}
.pulse .gone{color:#97483d}
.clock a{text-underline-offset:3px;text-decoration-style:dotted;width:fit-content}
.clock a:hover{color:var(--key)}
.clock a{color:var(--muted);font-size:12px}
.seek{position:relative;flex:1;display:flex;align-items:center;min-width:75px}
#slider{width:100%;margin:0;appearance:none;height:6px;border-radius:8px;background:linear-gradient(to right,var(--key) var(--p,0%),#dfe5db var(--p,0%));cursor:pointer;accent-color:var(--key)}
#slider::-webkit-slider-thumb{appearance:none;border-radius:50%;width:16px;height:16px;border:3px solid white;background:var(--key);box-shadow:0 0 0 1px var(--key),0 2px 5px #0d443726}
#slider::-moz-range-thumb{border-radius:50%;width:11px;height:11px;border:2px solid white;background:var(--key);box-shadow:0 0 0 1px var(--key)}
#slider:focus-visible{outline-offset:7px}
#speed{padding-inline:6px;min-width:62px;background:var(--paper)}
.foot{justify-content:space-between;gap:15px}
#failure{margin:10vh auto;max-width:580px;padding:20px}
dialog{max-width:min(540px,92vw);border:1px solid var(--line);border-radius:16px;color:var(--ink);background:var(--paper);padding:24px;line-height:1.6}
dialog::backdrop{background:#1933307d}
dialog p{margin-top:12px}
dialog .row{justify-content:space-between}
#hashes{font:12px/1.7 Consolas,monospace;white-space:pre-wrap}
@media(min-width:1050px) and (min-height:670px){body{height:100vh;height:100dvh}main,#deck{min-height:0}#deck{min-height:440px}}
@media(min-width:1750px){header{padding-block:20px}.map-title,.stats,.controls{padding:18px 22px}.metric{padding:0 22px 20px}.legend,.foot,dt,.metric,.tag,#sub{font-size:14px}}
@media(max-height:780px){:root{--gap:12px}header{padding-block:10px}.controls{padding-block:10px}.stats{padding-top:12px}.map-title{padding-block:8px;min-height:50px}.metric{padding-bottom:12px}}
@media(max-width:1200px){.stats{padding-inline:10px;gap:4px}.map-title{padding-inline:10px;gap:6px}.legend{gap:6px 13px}.tools{gap:7px}.tag{font-size:11px}.stats dt{font-size:11px}}
@media(max-width:1049px){#deck{display:flex;flex-direction:column}.open #side{width:240px}figure{min-height:min(65vw,520px)}.controls{position:sticky;bottom:6px;z-index:3}.foot{display:none}header{flex-wrap:wrap}.tools{flex-wrap:wrap}.stats{padding:14px 16px}.stats dt{font-size:12px}}
@media(max-width:740px){header{gap:8px}.clock strong{font-size:13px}.map-title{flex-wrap:wrap}.tools{margin:0}.switch button{padding:5px 9px}.controls{gap:5px;padding:9px 6px;flex-wrap:wrap}.seek{order:-1;flex-basis:100%;height:22px}.clock{margin-right:auto}#deck .content{flex-direction:column}.open #side{width:100%;max-height:300px;border-left:none;border-top:1px solid var(--line)}#list{flex:auto}.stats dd{font-size:15px}.legend{font-size:11px}#deck.open article{flex:auto}}
</style></head>
<body>
<svg width="0" height="0" style="position:absolute" aria-hidden="true"><defs>
<symbol id="logo" viewBox="0 0 32 32"><path d="M8 24 16 16l8 6M16 16V7M12 20H5m15-1 5-6"/><circle cx="16" cy="5" r="2.3"/><circle cx="7" cy="25" r="2.3"/><circle cx="25" cy="23" r="2.3"/><circle cx="26" cy="12" r="1.6"/><circle cx="16" cy="16" r="1.6"/></symbol>
<symbol id="plus" viewBox="0 0 24 24"><path d="M5 12h14M12 5v14"/></symbol>
<symbol id="minus" viewBox="0 0 24 24"><path d="M5 12h14"/></symbol>
<symbol id="full" viewBox="0 0 24 24"><path d="M9 4H4v5m11-5h5v5M9 20H4v-5m11 5h5v-5M9 9l-5-5m11 5 5-5M9 15l-5 5m11-5 5 5"/></symbol>
<symbol id="close" viewBox="0 0 24 24"><path d="m6 6 12 12m0-12L6 18"/></symbol>
<symbol id="fit" viewBox="0 0 24 24"><path d="M9 4H4v5m11-5h5v5M9 20H4v-5m11 5h5v-5M9 9h6v6H9z"/></symbol>
<symbol id="next" viewBox="0 0 24 24"><path d="M5 5v14l11-7zM19 5v14"/></symbol>
<symbol id="prev" viewBox="0 0 24 24"><path d="M19 5v14L8 12zM5 5v14"/></symbol>
<symbol id="start" viewBox="0 0 24 24"><path d="M6 4v16l14-8z"/></symbol>
<symbol id="stop" viewBox="0 0 24 24"><path d="M6 4h4v16H6zM14 4h4v16h-4z"/></symbol>
<symbol id="info" viewBox="0 0 24 24"><circle cx="12" cy="12" r="9"/><path d="M12 11v5m0-9v.25"/></symbol>
</defs></svg>
<header><div class="logo"><svg><use href="#logo"/></svg></div>
<div><h1>Карта роста</h1><p id="sub">Колония · Сравнение записей</p></div>
<div class="tools"><div class="switch" aria-label="Вид сети">
<button data-mode="tree" aria-pressed="true">Ветви</button><button data-mode="time">Возраст</button><button data-mode="flow">Поток</button>
</div><div class="zoom"><button id="minusBtn" aria-label="Уменьшить"><svg><use href="#minus"/></svg></button><output id="percent">100%</output><button id="plusBtn" aria-label="Увеличить"><svg><use href="#plus"/></svg></button>
<button id="home" title="Показать карту · F" aria-label="Показать карту"><svg><use href="#fit"/></svg></button></div>
<button id="help" class="edge" title="Как читать карту" aria-label="Как читать карту"><svg><use href="#info"/></svg></button></div></header>
<p id="failure" role="status">Открываем записи…</p>
<main hidden><section id="deck"></section>
<div class="legend" id="legend"></div>
<section class="controls" aria-label="Воспроизведение">
<div class="cluster"><button id="back" title="Предыдущий такт · ←" aria-label="Предыдущий такт"><svg><use href="#prev"/></svg></button>
<button class="solid" id="play" aria-label="Смотреть" title="Смотреть · Пробел"><svg><use href="#start"/></svg></button>
<button id="forward" title="Следующий такт · →" aria-label="Следующий такт"><svg><use href="#next"/></svg></button></div>
<div class="clock"><strong id="when"></strong><a id="tick" title="Скопируйте ссылку на этот такт и вид карты"></a></div>
<div class="seek"><input type="range" id="slider" min="0" step="1" aria-label="Общий такт"></div>
<button id="find" class="edge" title="Следующее обнаружение жилы">К находке</button>
<button id="event" class="edge" title="Следующая первая выемка на одном из участков">К добыче</button>
<select id="speed" class="edge" aria-label="Скорость"><option value=".25">×0,25</option><option value=".5">×0,5</option><option value="1" selected>×1</option><option value="2">×2</option><option value="4">×4</option></select>
</section>
<div class="foot"><span>Пробел · воспроизведение　 ← → · такт　 1 / 2 / 3 · развернуть　 Esc · сравнение</span><span>Колесо · масштаб　 Перетаскивание · сдвиг</span></div></main>
<dialog id="about"><div class="row"><h2>Как читать карту</h2><button id="dismiss" aria-label="Закрыть"><svg><use href="#close"/></svg></button></div>
<p>Общий такт показывает три независимых прогона. Толщина канала зависит от накопленного потока. Тонкие ветви разведки ещё не переносили груз. «Поиск» считает подключённые кончики таких ветвей без выемки и груза. «Поток» считает рёбра с грузом за этот такт. Перемычки образуют петли. У развилки есть минимум два дочерних узла. Статистика развилок исключает сам корень.</p>
<p>Цвет возраста отмечает появление нынешнего узла. Знаки + и − показывают, сколько узлов появилось и выбыло за такт. Перенос слота учитывается в обоих числах. В режиме «Возраст» рыжие кольца отмечают прошлые позиции выбывших узлов. Причина выбытия неизвестна. Поток выделяет рёбра, по которым груз шёл в данном такте. На общем плане близкие грузы показаны одной меткой. Нажмите «Груз» или G, чтобы скрыть или показать метки. Масса указана в единицах учёта, 100 000 единиц составляют 1 М.</p>
<p>Пока отростки ищут руду, скрытые жилы не видны. Нажмите «Геология», чтобы показать их пунктиром. Цвет появляется при первом наблюдении или выемке. «К находке» ведёт к первой записи открытой грани каждой жилы. На этом такте кольцо отмечает её точку. Если в записи нет такой отметки, время обнаружения остаётся неизвестным. Окрашенный контур показывает проекцию исходного запаса. Освоение начинается с первой подтверждённой выемки. Кнопка «К добыче» переходит к следующей первой выемке среди видимых карт. На раскрытой карте выберите жилу для приближения. «К ветвям» приближает участок у корня, «К сети» вмещает живые узлы, F возвращает всю карту. При воспроизведении выбранное окно остаётся на месте. На мини-карте щёлкните по нужному участку. Снимите «Обзор», если он закрывает ветви. Мелкие кольца развилок прорежены на тесных участках. Счётчик охватывает всю карту. Толщина указана по границам блока. Ссылка под часами сохраняет такт, выбор карты и режим. В новых записях снятая доля считается по толщине каждого столбца. В старых записях без наблюдений видна только выемка. Горизонтали интерполированы между измеренными высотами при старте.</p>
<p id="hashes"></p></dialog>
<script>/*APP*/</script></body></html>`;

async function browser(payload,linkWidth) {
  "use strict";
  const $=id=>document.getElementById(id), put=(el,s)=>{s=String(s);if(el.textContent!==s)el.textContent=s;};
  try {
    const bytes=Uint8Array.from(atob(payload),c=>c.charCodeAt(0));
    const stream=new Blob([bytes]).stream().pipeThrough(new DecompressionStream("gzip"));
    const cases=await new Response(stream).json();
    const [w,d,,hz]=cases[0].info, end=cases[0].f.length-1;
    const whole=new Intl.NumberFormat("ru-RU"), number=n=>whole.format(n);
    const fraction=new Intl.NumberFormat("ru-RU",{maximumFractionDigits:2});
    const metre=dm=>fraction.format(dm/10)+" м";
    const time=t=>{
      const sec=Math.floor(t/hz);
      return Math.floor(sec/60)+":"+String(sec%60).padStart(2,"0")+","+
        String(Math.floor(t%hz*100/hz)).padStart(2,"0");
    };
    const ore=m=>m===17?"Феррит":m===18?"Богатая руда":"Энергоноситель";
    const dye=m=>m===17?"#b76d30":m===18?"#93402d":"#7062a2";
    const phr=n=>n===1?"Одна жила":n===3?"Три жилы":n===10?"Десять жил":number(n)+
      (n%100>10&&n%100<15?" жил":n%10===1?" жила":[2,3,4].includes(n%10)?" жилы":" жил");
    const neat=n=>{const base=10**Math.floor(Math.log10(n));return [1,2,5,10].map(v=>base*v).filter(v=>v<=n).at(-1)||base;};
    const clamp=(v,a,b)=>Math.max(a,Math.min(b,v));
    let tick=end, open=-1, mode="tree", playing=false, clock=0, playTick=0, pending=0, loop=0;
    const cam={x:w/2,z:d/2,zoom:1};
    let navigatorOn=true;
    const deck=$("deck");
    const side=document.createElement("aside");
    side.id="side";
    side.innerHTML='<div class="side-title"><h3>Залежи</h3><button class="edge" id="toNet">К сети</button></div><div id="list"></div><div class="subtle" id="sideNote"></div>';
    const chosen=[...new Set(cases.flatMap(c=>c.regions.map(b=>b[7])))].sort();
    const ordered=times=>[...new Set(times)].sort((a,b)=>a-b);
    // Only a positive published observation is proof of discovery. As in
    // harvest.csv, an overlapping ore face cannot identify two different sites.
    function sightings(c){
      const seen=c.regions.map(()=>null);
      if(!c.detailed)return seen;
      for(const frame of c.f){
        const s=frame.sense;
        for(let k=0;k<s.length;k+=4){
          const x=s[k],y=s[k+1],z=s[k+2],m=s[k+3];
          if(m<0)continue;
          let id=-1;
          for(const b of c.regions){
            if(b[7]!==m || x<b[1] || x>=b[4] || y<b[2] || y>=b[5] || z<b[3] || z>=b[6])continue;
            if(id!==-1){id=-1;break}
            id=b[0];
          }
          if(id>=0)seen[id]??={tick:frame.a[0],x,y,z};
        }
      }
      return seen;
    }
    const observations=cases.map(sightings);
    const byFind=observations.map(s=>ordered(s.filter(Boolean).map(p=>p.tick)));
    const allFinds=ordered(byFind.flat());
    const finds=()=>open<0?allFinds:byFind[open];
    const byCase=cases.map(c=>ordered(c.regions.map(b=>b[9]).filter(t=>t>=0)));
    const allEvents=ordered(byCase.flat());
    const events=()=>open<0?allEvents:byCase[open];
    const cargo=document.createElement("button");
    cargo.id="cargo";
    cargo.innerHTML='<i class="circle" aria-hidden="true"></i>Груз';
    cargo.setAttribute("aria-keyshortcuts","G");
    let showCargo=true,showGeology=false;
    const geology=document.createElement("button");
    geology.textContent="Геология";
    geology.setAttribute("aria-pressed","false");
    geology.title="Показать исходные залежи, пока колония их ищет";
    geology.onclick=()=>{
      showGeology=!showGeology;
      geology.setAttribute("aria-pressed",String(showGeology));
      for(const v of views)v.hint.hidden=true;
      dirty();
    };
    function cargoLabel(){
      cargo.setAttribute("aria-pressed",String(showCargo));
      cargo.title=(showCargo?"Скрыть":"Показать")+" метки груза · G";
    }
    cargoLabel();
    cargo.onclick=()=>{showCargo=!showCargo;cargoLabel();dirty();};
    const scent=c=>c.scent?"чутьё от "+metre(c.scent[0])+" до "+metre(c.scent[1]):"";
    const same=cases.every(c=>scent(c)===scent(cases[0]));
    const profile=same?scent(cases[0]):"настройки в справке";
    put($("sub"),"Колония  ·  "+fraction.format(w/10)+" × "+metre(d)+"  ·  "+hz+" тактов/с"+(profile?"  ·  "+profile:""));
    put($("hashes"),cases.map(c=>phr(c.regions.length)+(scent(c)?" · "+scent(c):"")+"  ·  "+c.hash).join("\n"));
    const swatches=new Map();
    function legend(){
      swatches.clear();
      const root=$("legend");
      root.replaceChildren();
      function mark(text,cls,style) {
        const line=document.createElement("span"), icon=document.createElement("i");
        icon.className=cls;
        icon.style.cssText=style;
        line.append(icon,text);
        root.append(line);
        return line;
      }
      mark("Корень","circle","width:13px;height:13px;box-shadow:inset 0 0 0 2px white;background:#075c51");
      if(mode==="tree"){
        if(cases.some(c=>c.detailed)){
          mark("Канал","line","");
          mark("Разведка","line","background:#4d9e80;height:1.5px");
          mark("Перемычка","line","background:#86a38d;height:1px");
        } else mark("Связь с корнем","line","background:#2b9681;height:2px");
      } else if(mode==="time") {
        mark("Выбыли за такт","circle","border-color:#a04434;background:transparent");
        mark("Раньше → позже","line","width:63px;background:linear-gradient(90deg,#41e1cc,#ffaf45);box-shadow:0 0 0 1px #426958");
      } else {
        mark("Перенос за такт","line","background:#067b6b;height:3px");
      }
      mark("Развилка","circle","");
      mark("Фронт","circle","background:#2b9883;border:2px solid white;box-shadow:0 0 0 1px #2b9883");
      root.append(cargo);
      if(cases.some(c=>c.regions.length))root.append(geology);
      for(const m of chosen)swatches.set(m,mark(ore(m),"swatch","background:"+dye(m)));
    }
    function contours(g) {
      // Linear interpolation of equal-height crossings in measured triangles.
      const {x,z,y}=g, all=y.flat();
      const lo=Math.min(...all), hi=Math.max(...all);
      if(lo===hi)return [];
      const step=Math.max(1,neat((hi-lo)/5));
      const paths=[];
      for(let h=Math.floor(lo/step)*step+step;h<hi;h+=step) {
        const path=new Path2D();
        function triangle(a,b,c){
          let first=null;
          for(const [s,p] of [[a,b],[b,c],[c,a]]) {
            if((s[2]<h)===(p[2]<h))continue;
            const k=(h-s[2])/(p[2]-s[2]);
            const pt=[s[0]+(p[0]-s[0])*k,s[1]+(p[1]-s[1])*k];
            if(first){path.moveTo(...first);path.lineTo(...pt);}else first=pt;
          }
        }
        for(let r=1;r<z.length;r++)for(let j=1;j<x.length;j++){
          const a=y[r-1][j-1],b=y[r-1][j],c=y[r][j],e=y[r][j-1];
          if(h<=Math.min(a,b,c,e)||h>Math.max(a,b,c,e))continue;
          const q=[x[j-1]+.5,z[r-1]+.5,a],t=[x[j]+.5,z[r]+.5,c];
          triangle(q,[x[j]+.5,z[r-1]+.5,b],t);
          triangle(q,t,[x[j-1]+.5,z[r]+.5,e]);
        }
        paths.push(path);
      }
      return paths;
    }
    function create(record,index){
      const card=document.createElement("article");
      card.innerHTML='<div class="map-title"><h2></h2><span class="tag"></span>'+
        '<button class="detail edge" title="Показать ветвление у корня">К ветвям</button>'+
        '<button class="navigator edge" title="Показать или скрыть мини-карту">Обзор</button><button class="openBtn"><svg><use href="#full"/></svg></button></div>'+
        '<div class="content"><div class="plot"><figure><canvas tabindex="0"></canvas>'+
        '<button class="locator" hidden title="Выберите участок карты" aria-label="Перенести фокус по карте. Ввод возвращает к корню"><canvas aria-hidden="true"></canvas></button>'+
        '<div class="bubble" hidden></div></figure>'+
        '<dl class="stats"><div><dt>Связано</dt><dd></dd></div><div><dt>Развилки</dt><dd></dd></div><div><dt>В пути</dt><dd></dd></div><div><dt>Доставлено</dt><dd></dd></div></dl>'+
        '<div class="pulse" title="Поисковые кончики · появилось и выбыло узлов · рёбер с грузом за этот такт"><span></span><span><b class="gain"></b> / <b class="gone"></b></span><span></span></div>'+
        '<div class="metric"><span class="subtle">Извлечено</span><span class="bar"><i></i></span><output></output></div></div></div>';
      deck.append(card);
      const find=q=>card.querySelector(q);
      const title=phr(record.regions.length);
      put(find("h2"),title);
      const action=find(".openBtn");
      action.onclick=()=>expand(open===index?-1:index);
      action.title="Развернуть · "+(index+1);
      action.setAttribute("aria-label","Развернуть · "+title);
      const canvas=find("canvas");
      canvas.setAttribute("aria-label","Карта сети · "+title);
      const item={
        ...record, shift:linkWidth(record.f), observed:observations[index],
        pulse:[find(".pulse span"),find(".gain"),find(".gone"),find(".pulse span:last-child")], index, card, canvas, plot:find("figure"), action, hint:find(".bubble"),
        metrics:[...card.querySelectorAll("dd")], tag:find(".tag"), bar:find(".bar i"), progress:find("output"),
        details:find(".content"), context:canvas.getContext("2d",{alpha:false}),
        oreShapes:record.columns?.map(oreShape),
        lines:contours(record.ground), nodes:[],last:-1, hits:[],
        known:record.regions.length>0 && record.regions.every(b=>b[8]>=0 && b[12]>=0 && b[8]-b[10]===b[12]),
        total:record.regions.reduce((s,b)=>s+Math.max(b[8],0),0)
      };
      item.locator=find(".locator");
      item.mini=find(".locator canvas");
      item.nav=find(".navigator");
      find(".detail").onclick=()=>focusBranches(item);
      item.nav.onclick=()=>{navigatorOn=!navigatorOn;dirty();};
      item.locator.onclick=e=>{
        const root=item.nodes[0];
        if(e.detail===0 && root)return setCam(root.x+.5,root.z+.5,cam.zoom);
        const r=item.mini.getBoundingClientRect(), v=item.miniView;
        if(!v || !r.width || !r.height)return;
        const x=((e.clientX-r.left)*v.width/r.width-v.x)/v.s;
        const z=((e.clientY-r.top)*v.height/r.height-v.z)/v.s;
        setCam(x,z,cam.zoom);
      };
      gestures(item);
      return item;
    }
    function seek(c,t) {
      if(t===c.last)return;
      if(t<c.last || c.last<0){
        c.nodes=[];c.bridges=new Set();
        c.last=-1;
        c.sites=c.regions.map(()=>({n:0,mass:0,found:null,holes:new Map()}));
      }
      c.gone=[];
      c.born=0;
      for(let j=c.last+1;j<=t;j++){
        const {n,r,h,rgb,bits,links}=c.f[j];
        for(let i=0;i<n.length;i+=6){
          const id=n[i], x=n[i+1], y=n[i+2], z=n[i+3], prev=c.nodes[id];
          const state=n[i+5], born=(state&1) && (!prev || !(prev.state&1) || prev.x!==x || prev.y!==y || prev.z!==z);
          // Compare only the two adjacent published frames, even on a seek
          // or skipped video frame. A moved live slot ends its former node.
          if(j===t && j>0){
            if(born)c.born++;
            if((prev?.state&1) && (born || !(state&1)))c.gone.push(prev.x,prev.z);
          }
          const p=prev || {role:0};
          p.x=x;p.y=y;p.z=z;p.parent=n[i+4];p.state=state;
          if(born){p.age=j;p.rgb=rgb;}
          c.nodes[id]=p;
        }
        for(const code of r)c.nodes[code>>3].role=code&7;
        for(const code of bits||[]){
          const p=c.nodes[code>>9];
          p.scout=!!(code&8);
          p.band=(code>>4)&31;
        }
        for(const code of links||[]){
          if(code>0)c.bridges.add(code);else c.bridges.delete(-code);
        }
        for(let i=0;i<h.length;i+=5){
          const v=c.sites[h[i]];
          if(!v)continue;

          v.n++;
          v.mass+=h[i+4];
          const q=h[i+1]+w*h[i+3];
          v.holes.set(q,(v.holes.get(q)||0)+1);
        }
      }
      for(let i=0;i<c.sites.length;i++){
        const obs=c.observed[i];
        c.sites[i].found=obs && obs.tick<=t ? obs.tick : null;
      }
      c.last=t;
      // Verify parent chains independently of traffic.
      const nodes=c.nodes;
      for(const p of nodes){p.kids=0;p.dist=p.parent<0?0:-1;}
      const stack=[];
      let searching=0;
      for(let id=1;id<nodes.length;id++){
        const p=nodes[id];
        if(p.state!==3)continue;
        if(p.scout && (p.role&7)===1)searching++;
        nodes[p.parent].kids++;
        let q=p;
        while(q.dist<0){
          stack.push(q);
          if(stack.length>nodes.length)throw Error("Цикл в записях связей");
          q=nodes[q.parent];
        }
        while(stack.length){
          const a=stack.pop(), b=nodes[a.parent];
          a.dist=b.dist+Math.hypot(a.x-b.x,a.y-b.y,a.z-b.z);
        }
      }
      const {a,b}=c.f[t];
      [a[3],b[4],a[6],a[7]].forEach((v,i)=>put(c.metrics[i],number(v)));
      const canopy=c.f[t].canopy;
      c.searching=searching;
      [canopy?"Поиск "+number(searching):"Фронты "+number(b[1]),"+"+number(c.born),
       "−"+number(c.gone.length/2),canopy?"Поток "+number(canopy[2]):""]
        .forEach((s,i)=>put(c.pulse[i],s));
      const found=c.sites.filter(s=>s.found!==null).length;
      const incomplete=c.sites.some(s=>s.n && s.found===null);
      const caption=incomplete?"Отметок ":"Найдено ";
      put(c.tag,c.regions.length?(c.detailed?caption+found+" · ":"")+"Добыча "+b[6]+" / "+c.regions.length:"Геология");
      const units=c.sites.reduce((s,v)=>s+v.n,0);
      const measured=c.known && c.total>0 && !b[7];
      const percent=measured ? units/c.total*100 : 0;
      c.bar.parentElement.hidden=!measured;
      c.bar.style.width=percent+"%";
      put(c.progress,measured ? fraction.format(percent)+"%" : number(a[5])+" ед.");
    }
    function extent(c) {
      const width=c.canvas.clientWidth,height=c.canvas.clientHeight;
      const s=cam.zoom*Math.min((width-24)/w,(height-42)/d);
      const x=width/2-cam.x*s,z=height/2-5-cam.z*s;
      return {width,height,s,x,z,X:v=>x+(v+.5)*s,Z:v=>z+(v+.5)*s};
    }
    function oreShape(pairs){
      if(!pairs)return null;
      const depths=new Map(),fill=new Path2D(),edge=new Path2D();
      for(let i=0;i<pairs.length;i+=2)depths.set(pairs[i],pairs[i+1]);
      for(const cell of depths.keys()){
        const a=cell%w,b=Math.floor(cell/w);
        fill.rect(a,b,1,1);
        if(!a || !depths.has(cell-1)){edge.moveTo(a,b);edge.lineTo(a,b+1);}
        if(a===w-1 || !depths.has(cell+1)){edge.moveTo(a+1,b);edge.lineTo(a+1,b+1);}
        if(!depths.has(cell-w)){edge.moveTo(a,b);edge.lineTo(a+1,b);}
        if(!depths.has(cell+w)){edge.moveTo(a,b+1);edge.lineTo(a+1,b+1);}
      }
      return {depths,fill,edge};
    }
    function world(c,ctx,v) {
      const {width,height,x,z,s,X,Z}=v;
      ctx.fillStyle="#f8f5eb";
      ctx.fillRect(0,0,width,height);
      ctx.save();
      ctx.translate(x,z);
      ctx.scale(s,s);
      ctx.beginPath();ctx.rect(0,0,w,d);ctx.clip();
      ctx.fillStyle="#f3eedf";
      ctx.fillRect(0,0,w,d);
      ctx.lineWidth=.85/s;
      ctx.strokeStyle="rgba(133,114,72,.26)";
      for(const line of c.lines)ctx.stroke(line);
      const grid=neat(110/s);
      ctx.strokeStyle="rgba(95,105,88,.14)";
      ctx.lineWidth=.65/s;
      ctx.beginPath();
      for(let i=grid;i<w;i+=grid){ctx.moveTo(i,0);ctx.lineTo(i,d);}
      for(let i=grid;i<d;i+=grid){ctx.moveTo(0,i);ctx.lineTo(w,i);}
      ctx.stroke();
      ctx.lineWidth=1.2/s;
      ctx.strokeStyle="#c6c4b4";
      ctx.strokeRect(0,0,w,d);
      ctx.restore();
      c.hits=[];
      c.regions.forEach((b,j)=>{
        const site=c.sites[j], color=dye(b[7]), depth=b[5]-b[2];
        const l=x+b[1]*s,r=x+b[4]*s,u=z+b[3]*s,bottom=z+b[6]*s;
        const area=(b[4]-b[1])*(b[6]-b[3])*depth;
        const shape=c.oreShapes?.[j];
        const certain=(shape || b[8]===area) && b[8]===b[10]+b[12] && !c.f[tick].b[7];
        const drawShape=(fill=false)=>{
          if(!shape){
            if(fill)ctx.fillRect(l,u,r-l,bottom-u);
            else ctx.strokeRect(l,u,r-l,bottom-u);
            return;
          }
          ctx.save();ctx.translate(x,z);ctx.scale(s,s);
          if(fill)ctx.fill(shape.fill);
          else{ctx.lineWidth/=s;ctx.setLineDash(ctx.getLineDash().map(a=>a/s));ctx.stroke(shape.edge);}
          ctx.restore();
        };
        if(!site.n && site.found===null){
          if(!showGeology)return;
          ctx.save();ctx.setLineDash([3,3]);ctx.strokeStyle="#9b917f";ctx.lineWidth=1;
          drawShape();ctx.restore();
          c.hits.push({cx:(l+r)/2,cz:(u+bottom)/2,l,r,u,bottom,j,hidden:true});
          return;
        }
        ctx.globalAlpha=.75;
        ctx.fillStyle=color;
        drawShape(true);
        if(certain){
          ctx.fillStyle="#f3eedf";
          for(const [q,num] of site.holes){
            const initial=shape?shape.depths.get(q):depth;
            if(!initial)continue;
            ctx.globalAlpha=clamp(num/initial,0,1);
            ctx.fillRect(x+(q%w)*s,z+Math.floor(q/w)*s,s+.05,s+.05);
          }
        }
        ctx.globalAlpha=1;
        ctx.strokeStyle=color;
        ctx.lineWidth=1;
        drawShape();
        const cx=(l+r)/2,cz=(bottom+u)/2;
        if(r-l<5 || bottom-u<5){
          dot(ctx,cx,cz,3.4,certain && site.n===b[8]?"#f3eedf":color,color,1.1);
        }
        if(site.found===tick || (site.n && c.f[tick].h[0]===j)){
          ctx.strokeStyle=color;ctx.lineWidth=1.6;
          if(shape)drawShape();else ctx.strokeRect(l-3,u-3,r-l+6,bottom-u+6);
        }
        c.hits.push({cx,cz,l,r,u,bottom,j});
      });
    }
    function dot(ctx,x,y,r,fill,line,lw){
      ctx.beginPath();ctx.arc(x,y,r,0,Math.PI*2);
      ctx.fillStyle=fill;ctx.fill();
      if(line){ctx.strokeStyle=line;ctx.lineWidth=lw;ctx.stroke();}
    }
    function pen(ctx,path,color,size){
      ctx.lineWidth=size;
      ctx.strokeStyle=color;
      ctx.stroke(path);
    }

    // A quiet locator of connected edges on the full physical footprint.
    // No ore or future node positions. Use the same yaw, aspect and centre
    // convention as the main viewport, even if the canvas is fractional.
    function locator(c,v,dpi) {
      const enabled=open===c.index && cam.zoom>1 && v.width>=580;
      c.nav.disabled=!enabled;
      c.nav.setAttribute("aria-pressed",String(enabled && navigatorOn));
      c.locator.hidden=!(enabled && navigatorOn);
      const mini=c.mini;
      if(c.locator.hidden || !mini.clientWidth || !mini.clientHeight)return;
      const width=mini.clientWidth, height=mini.clientHeight;
      const cw=Math.round(width*dpi),ch=Math.round(height*dpi);
      if(mini.width!==cw || mini.height!==ch){mini.width=cw;mini.height=ch;}
      const ctx=mini.getContext("2d",{alpha:false});
      const s=Math.min((width-8)/w,(height-8)/d);
      const x=(width-w*s)/2,z=(height-d*s)/2;
      c.miniView={s,x,z,width,height};
      const X=p=>x+(p+.5)*s,Z=p=>z+(p+.5)*s;
      ctx.setTransform(dpi,0,0,dpi,0,0);
      ctx.fillStyle="#f8f5eb";ctx.fillRect(0,0,width,height);
      ctx.fillStyle="#e9e6d7";ctx.fillRect(x,z,w*s,d*s);
      const path=new Path2D(), tips=[];
      for(const p of c.nodes){
        if(p.state!==3 || p.parent<0)continue;
        if(p.scout && (p.role&7)===1)tips.push(p);
        const parent=c.nodes[p.parent];
        path.moveTo(X(parent.x),Z(parent.z));path.lineTo(X(p.x),Z(p.z));
      }
      pen(ctx,path,"#648c7d",.85);
      for(const p of tips)dot(ctx,X(p.x),Z(p.z),1.25,"#005441","#f8f5eb",.5);
      const root=c.nodes[0];
      if(root?.state===3)dot(ctx,X(root.x),Z(root.z),2,"#094e41");
      const l=clamp(-v.x/v.s,0,w),r=clamp((v.width-v.x)/v.s,0,w);
      const t=clamp(-v.z/v.s,0,d),b=clamp((v.height-v.z)/v.s,0,d);
      const box=[x+l*s,z+t*s,(r-l)*s,(b-t)*s];
      ctx.fillStyle="#ffcc414d";ctx.fillRect(...box);
      ctx.lineWidth=3;ctx.strokeStyle="#fffdf7";ctx.strokeRect(...box);
      ctx.lineWidth=1.4;ctx.strokeStyle="#6d411f";ctx.strokeRect(...box);
    }
    function draw(c) {
      const {canvas,context:ctx,nodes}=c, v=extent(c);
      const {s,width,height,X,Z}=v;
      if(!(s>0))return;
      const dpi=Math.min(devicePixelRatio||1,2.5);
      const cw=Math.round(width*dpi),ch=Math.round(height*dpi);
      if(canvas.width!==cw || canvas.height!==ch){canvas.width=cw;canvas.height=ch;}
      ctx.setTransform(dpi,0,0,dpi,0,0);
      world(c,ctx,v);
      const fat=open>=0?1.24:1;
      const detail=c.index===open && c.detailed && mode!=="flow";
      const thin=detail?clamp(.75+.13*s,.82,2):clamp(.7+.22*s,.82,2.3)*fat;
      ctx.lineCap=ctx.lineJoin="round";
      const layers=new Map(), ages=new Map(), seams=new Path2D(), dormant=new Path2D();
      for(const code of c.bridges){
        const a=nodes[code>>>c.shift],b=nodes[code&((1<<c.shift)-1)];
        if(!(a.state&1) || !(b.state&1))continue;
        const path=a.state===3?seams:dormant;
        path.moveTo(X(a.x),Z(a.z));path.lineTo(X(b.x),Z(b.z));
      }
      pen(ctx,dormant,"#978c78",thin*.85);
      pen(ctx,seams,mode==="flow"?"#b7bdb3":"#86a38d",thin*.85);
      const extentCut=20;
      for(let id=1;id<nodes.length;id++){
        const p=nodes[id];
        if(!(p.state&1))continue;
        const x=X(p.x),z=Z(p.z);
        if(x < -extentCut || z < -extentCut || x > width+extentCut || z > height+extentCut)continue;
        if(p.state!==3){dot(ctx,x,z,1,"#978c78");continue;}
        const prev=nodes[p.parent];
        const main=!!(p.role&4);
        const layer=(mode==="flow" && main?32:0)+(p.scout?-1:(p.band||0));
        if(!layers.has(layer))layers.set(layer,new Path2D());
        let path=layers.get(layer);
        if(mode==="time"){
          const color="rgb("+p.rgb.join(",")+")";
          if(!ages.has(color))ages.set(color,new Path2D());
          path=ages.get(color);
        }
        path.moveTo(X(prev.x),Z(prev.z));path.lineTo(x,z);
      }
      if(mode==="time"){
        for(const path of ages.values())pen(ctx,path,"#425d52",thin+(detail?1.1:2.2));
        for(const [color,path] of ages)pen(ctx,path,color,thin+(detail ? .16 : .55));
      } else {
        for(const layer of [...layers.keys()].sort((a,b)=>a-b)){
          const active=layer>=32, tier=active?layer-32:layer;
          const size=thin+(tier<0?0:.4+Math.sqrt(tier)*1.05)*fat;
          const color=mode==="flow"?(active?"#006657":"#adbcb2")
            :tier<0?"#4d9e80":tier<2?"#278573":"#075c51";
          pen(ctx,layers.get(layer),color,active?size+.95*fat:size);
        }
      }
      // Thin overlapping symbols at overview scale. Counters always use the
      // complete projection; the geometry beneath the symbols stays intact.
      const marked=new Set();
      // Thin markers on a world-anchored grid. Panning must not change the
      // representative just because a screen-space bucket moved by a pixel.
      const grid=detail?Math.max(1,Math.ceil(7/s)):0;
      for(let i=1;i<nodes.length;i++){
        const p=nodes[i];
        if(p.state!==3)continue;
        const x=X(p.x),z=Z(p.z);
        if(x< -10 || z< -10 || x>width+10 || z>height+10)continue;
        if(p.kids>1 && (s>=1 || !c.detailed)){
          const key=detail ? Math.floor(p.x/grid)+w*Math.floor(p.z/grid)
            : (Math.floor(x/10)<<16)+Math.floor(z/10);
          if(!marked.has(key)){
            marked.add(key);
            dot(ctx,x,z,detail?clamp(1.15+.25*s,1.45,2.6):2.5*fat,"#fffef7","#0e675a",detail?1:1.25);
          }
        }
        if(p.role&1)dot(ctx,x,z,detail?clamp(1.6+.36*s,2,3.7):clamp(1.35+s,1.8,3.7)*fat,"#2b9883","white",.85);
        if((p.role&2) && mode==="flow")dot(ctx,x,z,2.2*fat,"#c47732","white",1);
      }
      if(showCargo && c.f[tick].c.length){
        // At overview scale only paint actual packet centres that clear the
        // previous symbols. A screen grid bounds the overlap checks per item.
        const packet=c.f[tick].c, gap=9*fat, radius=clamp(1.72+.4*s,1.8,2.4)*fat;
        const stride=Math.ceil(width/gap)+3, buckets=new Map();
        packets: for(let j=0;j<packet.length;j+=5){
          const x=X(packet[j]),z=Z(packet[j+2]);
          if(x<0 || z<0 || x>width || z>height)continue;
          const key=Math.floor(x/gap)+stride*Math.floor(z/gap);
          for(let dz=-1;dz<=1;dz++){
            for(let dx=-1;dx<=1;dx++){
              const near=buckets.get(key+dx+dz*stride);
              if(!near)continue;
              for(const p of near)if((x-p[0])**2+(z-p[1])**2<gap*gap)continue packets;
            }
          }
          if(!buckets.has(key))buckets.set(key,[]);
          buckets.get(key).push([x,z]);
          dot(ctx,x,z,radius,"#ffcf43","#7b530b",.8);
        }
      }
      // A short-lived mark, never a line from a vacated slot to its reuse.
      if(mode==="time" && c.gone.length){
        ctx.beginPath();
        const r=clamp(1.9+s,2.3,4);
        for(let j=0;j<c.gone.length;j+=2){
          const x=X(c.gone[j]),z=Z(c.gone[j+1]);
          ctx.moveTo(x+r,z);
          ctx.arc(x,z,r,0,Math.PI*2);
        }
        ctx.lineWidth=1.2;
        ctx.strokeStyle="#a04434";
        ctx.stroke();
      }
      for(const sight of c.observed)if(sight?.tick===tick){
        const x=X(sight.x),z=Z(sight.z);
        dot(ctx,x,z,6*fat,"#fffef7","#8a561a",1.5);
        dot(ctx,x,z,2.5*fat,"#bf742a");
      }
      const root=nodes[0];
      if(root?.state===3){
        dot(ctx,X(root.x),Z(root.z),6.5*fat,"white","#075c51",2);
        dot(ctx,X(root.x),Z(root.z),3.5*fat,"#075c51");
      }
      if(c.index===open){
        ctx.font="600 12px Segoe UI, sans-serif";
        ctx.textAlign="center";ctx.textBaseline="middle";
        for(const hit of c.hits){
          const px=hit.cx,py=hit.u-14;
          if(px<9 || py<9 || px>width-9 || py>height-9)continue;
          dot(ctx,px,py,9.5,hit.hidden?"#8b897e":dye(c.regions[hit.j][7]),"#fffef9",1.5);
          ctx.fillStyle="white";
          ctx.fillText(String(hit.j+1),px,py);
          hit.label=[px,py];
        }
      }
      const scale=neat(Math.min(100,width*.25)/s);
      const left=14,right=left+scale*s,h=height-12;
      const path=new Path2D();
      path.moveTo(left,h-5);path.lineTo(left,h);path.lineTo(right,h);path.lineTo(right,h-5);
      pen(ctx,path,"#fffdf6",3.8);pen(ctx,path,"#384c46",1.25);
      ctx.font="600 11px Segoe UI, sans-serif";
      ctx.textBaseline="middle";
      ctx.textAlign="left";
      ctx.lineWidth=3;
      ctx.strokeStyle="#fffdf6";ctx.fillStyle="#344a43";
      ctx.strokeText(metre(scale),right+7,h-2);ctx.fillText(metre(scale),right+7,h-2);
      if(c.index===open)locator(c,v,dpi);
      else c.locator.hidden=true;
    }
    const views=cases.map(create);
    function fresh() {
      pending=0;
      for(const c of views)if(!c.card.hidden){seek(c,tick);draw(c);}
      for(const [m,label] of swatches){
        label.hidden=!showGeology && !views.some(c=>!c.card.hidden && c.regions.some((b,k)=>
          b[7]===m && (c.sites[k].n || c.sites[k].found!==null)));
      }
      if(open>=0)details(views[open]);
      $("slider").value=String(tick);
      $("slider").style.setProperty("--p",tick/end*100+"%");
      put($("when"),time(tick)+" / "+time(end));
      put($("tick"),"Такт "+number(tick)+" из "+number(end));
      put($("percent"),Math.round(cam.zoom*100)+"%");
      $("back").disabled=tick<=0;
      $("forward").disabled=tick>=end;
      $("minusBtn").disabled=cam.zoom<=1;
      $("plusBtn").disabled=cam.zoom>=32;
      const link=new URLSearchParams({tick,mode});
      if(open>=0){
        link.set("veins",views[open].regions.length);
        // Preserve F as an explicit overview. A link without at opens on
        // the branches, so omitting a deliberate 1x would lose user intent.
        if(cam.zoom>1 || views[open].detailed && extent(views[open]).s<2)
          link.set("at",[cam.x,cam.z,cam.zoom].map(n=>+n.toFixed(4)).join(","));
      }
      $("tick").href="#"+link.toString();
      $("find").hidden=!cases.some(c=>c.detailed);
      $("find").disabled=!finds().length;
      $("find").title=finds().length?"Следующая впервые замеченная жила":"Нет однозначных отметок обнаружения";
      $("event").disabled=!events().length;
      $("event").title=events().length
        ? "Следующая первая выемка "+(open<0?"на любой карте":"на открытой карте")
        : "В записи ещё нет выемок";
    }
    function dirty(){if(!pending)pending=requestAnimationFrame(fresh);}
    function move(t){
      const next=clamp(Math.round(t),0,end);
      if(next!==tick){
        tick=next;
        for(const c of views)c.hint.hidden=true;
        dirty();
      }
    }
    function setCam(x,z,zoom){
      cam.zoom=clamp(zoom,1,32);
      const ax=w/(cam.zoom*2),az=d/(cam.zoom*2);
      cam.x=clamp(x,ax,w-ax);
      cam.z=clamp(z,az,d-az);
      dirty();
    }
    function reset(){setCam(w/2,d/2,1);}
    function zoom(k){setCam(cam.x,cam.z,cam.zoom*k);}
    // One-shot framing, never called by seek, animation, resize or a mode
    // change. Bound both extremes so the first few nodes still have space
    // to grow and an established network reveals its individual segments.
    function focusBranches(c) {
      seek(c,tick);
      const root=c.nodes[0], v=extent(c);
      const base=v.s/cam.zoom;
      if(!root || !(base>0) || base>=2)return reset();
      let rx=0,rz=0;
      for(const p of c.nodes)if(p.state===3){
        rx=Math.max(rx,Math.abs(p.x-root.x));
        rz=Math.max(rz,Math.abs(p.z-root.z));
      }
      const fit=.85*Math.min((v.width-24)/(2*rx+1),(v.height-42)/(2*rz+1));
      setCam(root.x+.5,root.z+.5,clamp(fit,2,4)/base);
    }
    function fitNetwork() {
      const c=views[open];
      let x0=w,x1=0,z0=d,z1=0;
      for(const p of c.nodes)if(p.state&1){
        x0=Math.min(p.x,x0);z0=Math.min(p.z,z0);x1=Math.max(p.x,x1);z1=Math.max(p.z,z1);
      }
      if(x1<x0)return reset();
      setCam((x1+x0+1)/2,(z1+z0+1)/2,.82*Math.min(w/Math.max(1,x1-x0),d/Math.max(1,z1-z0)));
    }
    function details(c){
      const current=c.f[tick];
      const list=$("list");
      for(const b of c.regions){
        const site=c.sites[b[0]], el=list.children[b[0]];
        const hidden=!site.n && site.found===null && !showGeology;
        el.disabled=hidden;
        el.title=hidden?"Нет отметки жилы":"Приблизить залежь "+(b[0]+1);
        put(el.querySelector(".kind"),hidden?"Поиск":ore(b[7]));
        el.querySelector(".num").style.background=hidden?"#817f76":dye(b[7]);
        if(hidden){
          put(el.querySelector("output"),"");
          put(el.querySelector(".subtle"),"");
          el.querySelector(".bar").hidden=true;
          continue;
        }
        const confident=b[8]>0 && b[8]-b[10]===b[12] && !current.b[7];
        const pct=confident?100*site.n/b[8]:0;
        put(el.querySelector("output"),confident ? fraction.format(pct)+"%" : number(site.n)+" шт.");
        el.querySelector(".bar").hidden=!confident;
        el.querySelector("i").style.background=dye(b[7]);
        el.querySelector("i").style.width=pct+"%";
        const seen=site.found===null?(site.n?"Обнаружение не записано":""):"Находка "+time(site.found);
        const start=site.n?"Выемка "+time(b[9]):"Ещё не добывали";
        put(el.querySelector(".subtle"),[seen,start].filter(Boolean).join(" · "));
        el.title+=" · Толщина блока "+metre(b[5]-b[2]);
      }
      const extra=current.canopy;
      put($("sideNote"),(extra?"Перемычки "+extra[1]+"   ·   Активные рёбра "+extra[2]+"   ·   Усиленные "+extra[3]+"\n":"")+"Фронты "+current.b[1]+"   ·   Концы ветвей "+current.b[2]+"\n"+
        "Дальняя развилка "+metre(current.b[5])+"   ·   Потери "+number(current.a[8])+
        (current.b[7] ? "   ·   Вне разметки "+number(current.b[7]) : ""));
    }
    function expand(index){
      open=index;
      side.remove();
      deck.classList.toggle("open",index!==-1);
      for(const c of views){
        const active=index===c.index;
        c.card.hidden=index!==-1 && !active;
        c.hint.hidden=true;
        c.action.querySelector("use").setAttribute("href",active?"#close":"#full");
        c.action.title=active?"Сравнение · Esc":"Развернуть · "+(c.index+1);
        c.action.setAttribute("aria-label",c.action.title);
        if(!active)continue;
        c.details.append(side);
        const list=$("list");
        list.replaceChildren();
        for(const b of c.regions){
          const item=document.createElement("button");
          item.innerHTML='<span class="num"></span><span class="kind"></span><output></output><span class="subtle"></span><span class="bar"><i></i></span>';
          put(item.querySelector(".num"),b[0]+1);
          item.disabled=true;
          put(item.querySelector(".kind"),"Поиск");
          item.title="Приблизить залежь "+(b[0]+1);
          item.onclick=()=>pointAt(b);
          list.append(item);
        }
        $("toNet").onclick=fitNetwork;
      }
      if(index>=0 && mode!=="flow" && views[index].detailed)focusBranches(views[index]);
      else reset();
    }
    function pointAt(b){
      setCam((b[1]+b[4])/2,(b[3]+b[6])/2,.42*Math.min(w/(b[4]-b[1]),d/(b[6]-b[3])));
    }
    function gestures(c){
      const cv=c.canvas;
      const pos=e=>{const b=cv.getBoundingClientRect();return [e.clientX-b.left,e.clientY-b.top];};
      const pick=(x,z)=>c.hits.find(a=>(x>=a.l-5&&x<=a.r+5&&z>=a.u-5&&z<=a.bottom+5) ||
        (a.label&&Math.hypot(x-a.label[0],z-a.label[1])<10));
      let drag;
      cv.addEventListener("pointerdown",e=>{
        if(e.button!==0 || !e.isPrimary)return;
        cv.setPointerCapture(e.pointerId);
        const [x,z]=pos(e);
        drag={x,z,cx:cam.x,cz:cam.z,id:e.pointerId};
        c.hint.hidden=true;
      });
      cv.onlostpointercapture=()=>{drag=null;};
      cv.onpointercancel=()=>{drag=null;};
      cv.onpointerup=e=>{
        if(drag?.id!==e.pointerId)return;
        const saved=drag;drag=null;
        if(saved.moved || open!==c.index || tick!==c.last)return;
        const [x,z]=pos(e);
        const hit=pick(x,z);
        if(hit && Math.hypot(x-saved.x,z-saved.z)<5)pointAt(c.regions[hit.j]);
      };
      cv.onpointerleave=()=>{c.hint.hidden=true;};
      cv.onpointermove=e=>{
        const [x,z]=pos(e),v=extent(c);
        if(drag && drag.id===e.pointerId){
          if(!drag.moved && Math.hypot(x-drag.x,z-drag.z)<5)return;
          drag.moved=true;
          setCam(drag.cx-(x-drag.x)/v.s,drag.cz-(z-drag.z)/v.s,cam.zoom);
          return;
        }
        const h=pick(x,z);
        if(!h){c.hint.hidden=true;return;}
        const b=c.regions[h.j], s=c.sites[h.j];
        const left=b[8]>=0 && b[8]-b[10]===b[12] && !c.f[tick].b[7] ? "   Осталось "+number(b[8]-s.n) : "";
        put(c.hint,(h.hidden?"Нет отметки жилы":ore(b[7]))+" · "+(h.j+1)+"\nТолщина блока "+metre(b[5]-b[2])+"\nСнято "+number(s.n)+left+"\nМасса "+number(s.mass)+" ед.");
        c.hint.hidden=false;
        c.hint.style.left=clamp(x+14,5,v.width-c.hint.offsetWidth-5)+"px";
        c.hint.style.top=clamp(z+10,5,v.height-c.hint.offsetHeight-5)+"px";
      };
      cv.addEventListener("wheel",e=>{
        e.preventDefault();
        const [x,z]=pos(e),v=extent(c);
        const next=clamp(cam.zoom*Math.exp(-clamp(e.deltaY*(e.deltaMode===1?16:1),-300,300)*.0018),1,32);
        const k=(1-cam.zoom/next)/v.s;
        setCam(cam.x+(x-v.width/2)*k,cam.z+(z-v.height/2+5)*k,next);
        c.hint.hidden=true;
      },{passive:false});
      cv.ondblclick=()=>expand(open===c.index?-1:c.index);
    }

    function pause() {
      playing=false;
      cancelAnimationFrame(loop);
      $("play").querySelector("use").setAttribute("href","#start");
      $("play").setAttribute("aria-label","Смотреть");
      $("play").title="Смотреть · Пробел";
    }
    function advance(now){
      if(!playing)return;
      const next=playTick+Math.floor((now-clock)*hz*Number($("speed").value)/1000);
      move(next);
      if(tick===end)pause();
      else loop=requestAnimationFrame(advance);
    }
    function play(){
      if(playing)return pause();
      if(tick===end)move(0);
      playing=true;
      playTick=tick;clock=performance.now();
      $("play").querySelector("use").setAttribute("href","#stop");
      $("play").setAttribute("aria-label","Пауза");
      $("play").title="Пауза · Пробел";
      loop=requestAnimationFrame(advance);
    }
    function jump(t){pause();move(t);}
    $("speed").onchange=()=>{clock=performance.now();playTick=tick;};
    $("slider").max=String(end);
    $("slider").oninput=e=>jump(Number(e.target.value));
    $("play").onclick=play;
    $("forward").onclick=()=>jump(tick+1);
    $("back").onclick=()=>jump(tick-1);
    $("find").onclick=()=>{
      const times=finds();
      if(times.length)jump(times.find(t=>t>tick)??times[0]);
    };
    $("event").onclick=()=>{
      const times=events();
      if(times.length)jump(times.find(t=>t>tick)??times[0]);
    };
    $("home").onclick=reset;
    $("plusBtn").onclick=()=>zoom(1.5);
    $("minusBtn").onclick=()=>zoom(1/1.5);
    $("help").onclick=()=>{pause();$("about").showModal();};
    $("dismiss").onclick=()=>$("about").close();
    const modes=document.querySelectorAll("[data-mode]");
    for(const button of modes)button.onclick=()=>{
      mode=button.dataset.mode;
      for(const m of modes)m.setAttribute("aria-pressed",String(m===button));
      legend();
      dirty();
    };
    document.addEventListener("visibilitychange",()=>{if(document.hidden)pause();});
    window.addEventListener("keydown",e=>{
      if(e.ctrlKey||e.altKey||e.metaKey||$("about").open || e.target instanceof HTMLSelectElement)return;
      // Preserve native keyboard activation of every focused control.
      if(e.code==="Space" && e.target.closest?.("button,a"))return;
      switch(e.code){
        case "Space": if(!e.repeat)play(); break;
        case "ArrowLeft":jump(tick-(e.shiftKey?hz:1));break;
        case "ArrowRight":jump(tick+(e.shiftKey?hz:1));break;
        case "Home":jump(0);break;
        case "End":jump(end);break;
        case "Digit1":case "Digit2":case "Digit3":expand(Number(e.code.at(-1))-1);break;
        case "Escape":expand(-1);break;
        case "KeyF":reset();break;
        case "KeyG":if(!e.repeat)cargo.click();break;
        default:return;
      }
      e.preventDefault();
    });
    const watch=new ResizeObserver(dirty);
    for(const c of views)watch.observe(c.plot);
    $("failure").hidden=true;
    document.querySelector("main").hidden=false;
    // Match a native movie's displayed tick. Case selection uses the actual
    // ore count, so a different ordering of recordings cannot swap maps.
    function fromLink(){
      const p=new URLSearchParams(location.hash.slice(1));
      const t=p.get("tick");
      if(!/^\d{1,8}$/.test(t)||Number(t)>end)return;
      const index=p.has("veins")?cases.findIndex(c=>String(c.regions.length)===p.get("veins")):-1;
      const m=Array.from(modes).find(button=>button.dataset.mode===p.get("mode"));
      if(m && mode!==m.dataset.mode)m.click();
      jump(Number(t));
      expand(index);
      const at=p.get("at");
      if(index<0||!/^\d{1,7}(?:\.\d{1,4})?,\d{1,7}(?:\.\d{1,4})?,\d{1,2}(?:\.\d{1,4})?$/.test(at))return;
      const [x,z,k]=at.split(",").map(Number);
      if(x<w && z<d && k>=1 && k<=32)setCam(x,z,k);
    }
    window.addEventListener("hashchange",fromLink);
    fromLink();
    legend();
    fresh();
  } catch(e) {
    document.querySelector("main").hidden=true;
    $("failure").hidden=false;
    put($("failure"),"Не удалось прочитать запись. Откройте файл в современном браузере. "+e.message);
    console.error(e);
  }
}
if(require.main===module)main(process.argv.slice(2));
module.exports={record,main};

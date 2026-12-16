"use strict";
const fs=require("node:fs"), zlib=require("node:zlib"), path=require("node:path");
const assert=require("node:assert/strict");
const crypto=require("node:crypto");
const {audit}=require("./depth.cjs");
const Geometry=require("./geometry.js");
const {draw}=require("./rays.js");

function cast(buffer, pack, yaw, elevation, pitch=.025) {
  const size=[pack.nx,pack.ny,pack.nz].map(n=>n*pack.m/2);
  const side=Math.ceil(2*Math.hypot(...size)/pitch)+2, centre=side*pitch/2;
  const [a,e]=[yaw,elevation].map(n=>n*Math.PI/180);
  const ca=Math.cos(a),sa=Math.sin(a),ce=Math.cos(e),se=Math.sin(e);
  const {shell:p}=buffer,rotated=new Float32Array(p.length);
  for(let i=0;i<p.length;i+=7) {
    const x=p[i]-size[0],y=p[i+1]-size[1],z=p[i+2]-size[2];
    const front=x*sa+z*ca;
    rotated[i]=x*ca-z*sa+centre;
    rotated[i+1]=y*ce-front*se+centre;
    rotated[i+2]=front*ce+y*se;
  }
  return draw({shell:rotated},[0,1,2],side,side,pitch);
}

// Each pair gives a camera yaw and elevation in degrees. Scan both ends
// of each ray. None of these 24 views is used by studio_contact.py.
const angles=[[21,10],[44,23],[67,52],[123,12],[144,40],[168,61],[214,38],[258,68],[295,26],[313,35],[348,22],[16,73]];
function compare(art,cells,pitch){
 const result=[],bins=new Uint32Array(32768);
 let total=0,samples=0,over=0,sum=0;
 for(let a=0;a<art.length;a++) {
  let n=0,e=0,u=0;
  for(let d=0;d<2;d++) {
   const vs=art[a][d],ps=cells[a][d];
   for(let i=0;i<vs.length;i++){
    const v=vs[i],p=ps[i];
    if(!isFinite(v)&&!isFinite(p))continue;
    u++;total++;
    if(!isFinite(v)||!isFinite(p))continue;
    n++;samples++;
    const delta=Math.round(Math.abs(v-p));
    bins[delta]++;sum+=delta;if(delta>pitch){over++;e++;}
   }
  }
  result.push([100*n/u,100*e/n]);
 }
 const q=f=>{let i=0,n=0;while(n+bins[i]<=Math.floor((samples-1)*f))n+=bins[i++];return i;};
 return {samples,iou:100*samples/total,mae:sum/samples,median:q(.5),p95:q(.95),p99:q(.99),over:100*over/samples,views:result};
}

async function load(file) {
  const input=fs.readFileSync(file);
  const pack=await Geometry.unpack(zlib.gzipSync(input).toString("base64"));
  const atMode=mode=>Geometry.build(pack,{mode,part:"all",slice:0});
  const projections=mode=>{
    const mesh=atMode(mode);
    return angles.map(([a,e])=>cast(mesh,pack,a,e));
  };
  return {pack,projections,model:crypto.createHash("sha256").update(input).digest("hex")};
}

async function pair(root,baseline,name) {
  const control=path.join(baseline,name);
  const source=path.join(root,"data/asset-studio",name);
  const old=await load(path.join(control,"model.vxp"));
  const next=await load(path.join(source,"model.vxp"));
  const binding=(dir)=>JSON.parse(fs.readFileSync(path.join(dir,"binding.json"),"utf8"));
  const a=binding(control), b=binding(source);
  assert.equal(a.source_hash,b.source_hash);
  assert.equal(a.coverage,b.coverage);
  assert.equal(a.pitch_mm,b.pitch_mm);
  assert.equal(a.pack_hash,old.model);
  assert.equal(b.pack_hash,next.model);
  assert.deepEqual(a.size,b.size);
  assert.ok(!a.surface_fit && b.surface_fit==="six-views-v1");
  const art=next.projections("mesh");
  // Use one set of model depth maps for both measurements. Both bindings
  // have the same GLB, and no exploded or moving pose enters the comparison.
  const row=async(dir,instance)=>({
    model:instance.model,
    principal:await audit(path.join(dir,"model.vxp")),
    angled:compare(art,instance.projections("voxels"),b.pitch_mm)
  });
  const result={glb:b.source_hash,volume:await row(control,old),fitted:await row(source,next)};
  const x=result.volume,y=result.fitted;
  for(const [key,base] of Object.entries(x.principal.views)) {
    assert.ok(y.principal.views[key].iou+1e-5>=base.iou,name+" outline regressed at "+key);
  }
  assert.ok(y.principal.depthMm.p95<x.principal.depthMm.p95);
  assert.ok(y.principal.depthMm.p99<=x.principal.depthMm.p99);
  assert.ok(y.angled.iou>=x.angled.iou && y.angled.mae<x.angled.mae);
  assert.ok(y.angled.p95<x.angled.p95 && y.angled.p99<x.angled.p99);
  assert.ok(y.angled.views.every(([,over],i)=>over<x.angled.views[i][1]),
            name+" regressed at one of the held-out view pairs");
  console.log(name,"p95 in mm",x.principal.depthMm.p95,"to",y.principal.depthMm.p95,
              "oblique",x.angled.p95,"to",y.angled.p95,"views improved",y.angled.views.length);
  return result;
}

async function main(root,baseline,out) {
  const result={angles,rayStepMm:25,viewColumns:["silhouetteIoUPercent","overOneCellPercent"]};
  for(const rig of ["iris","fumarole"]) result[rig]=await pair(root,baseline,rig);
  if(out)fs.writeFileSync(out,JSON.stringify(result,null,2)+"\n");
}
if(require.main===module)main(...process.argv.slice(2)).catch(e=>{console.error(e);process.exitCode=1;});

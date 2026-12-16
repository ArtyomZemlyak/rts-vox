"use strict";
// Orthographic ray checks in rest space. F3 depths must match the occupied
// volume on every ray. Fine image geometry can lead or trail its owner.
const fs=require("node:fs");
const path=require("node:path");
const crypto=require("node:crypto");
const zlib=require("node:zlib");
const assert=require("node:assert/strict");
const Geometry=require("./geometry.js");

const {draw,trace}=require("./rays.js");

function plane(pack, model, cells, axes, samples, state) {
  const {visible,occupied,cols,w,h}=trace(pack,model,axes,samples,state);
  const rows=h/samples;
  const diagnostic=draw(cells,axes,w,h,pack.m/samples);
  const diffs=[];
  let biggest=null, discontinuities=0, outside=0;
  let common=0,artOnly=0,gridOnly=0;
  for(let y=0;y<h;y++)for(let x=0;x<w;x++){
    const index=y*w+x,cell=Math.floor(x/samples)+cols*Math.floor(y/samples);
    for(let side=0;side<2;side++) {
      const expected=occupied[side][cell],actual=diagnostic[side][index];
      if(!(actual===expected || Math.abs(actual-expected)<.001)){
        assert.fail("F3 ray mismatch at "+[x,y,side,axes].join(",")+" expected "+expected+" got "+actual);
      }
      const z=visible[side][index];
      if(!Number.isFinite(expected)) {
        if(Number.isFinite(z))artOnly++;
      } else if(!Number.isFinite(z))gridOnly++;
      else {
        common++;
        const delta=Math.abs(Math.round(z-expected));
        diffs.push(delta);
        if(delta>pack.pitch){
          // Separate a depth jump across a small contour from a surface with
          // no corresponding physical volume in its immediate neighbourhood.
          let distance=Infinity;
          const cx=Math.floor(x/samples), cy=Math.floor(y/samples);
          for(let yy=Math.max(0,cy-1);yy<=Math.min(rows-1,cy+1);yy++)
            for(let xx=Math.max(0,cx-1);xx<=Math.min(cols-1,cx+1);xx++)
              distance=Math.min(distance,Math.abs(z-occupied[side][yy*cols+xx]));
          if(distance<=pack.pitch+.001)discontinuities++;else outside++;
          if(!biggest || delta>biggest.delta){
            biggest={x,y,from:side===0?"low":"high",visible:Math.round(z),cell:expected,
              delta,nearby:Math.round(distance)};
          }
        }
      }
    }
  }
  return {rays:w*h*2,common,artOnly,gridOnly,diffs,biggest,discontinuities,outside};
}

async function audit(file, state) {
  const input=fs.readFileSync(file);
  const pack=await Geometry.unpack(zlib.gzipSync(input).toString("base64"));
  const build=mode=>Geometry.build(pack,{mode,part:"all",slice:0},state);
  const grid=build("voxels"),art=build("mesh");
  const samples=pack.pitch===100?4:8;
  const out={model:crypto.createHash("sha256").update(input).digest("hex"),pitch:pack.pitch,step:pack.pitch/samples,
             cells:grid.alive,rays:0,both:0,meshOnly:0,cellsOnly:0,views:{}};
  const depths=[];
  for(const [name,axes] of Object.entries({top:[0,2,1],side:[0,1,2],front:[2,1,0]})){
    const {rays,common,artOnly,gridOnly,diffs,biggest,discontinuities,outside}=plane(pack,art,grid,axes,samples,state);
    out.rays+=rays;out.both+=common;out.meshOnly+=artOnly;out.cellsOnly+=gridOnly;
    for(const x of diffs)depths.push(x);
    out.views[name]={common,artOnly,gridOnly,biggest,discontinuities,outside,iou:common/(common+artOnly+gridOnly)};
  }
  depths.sort((a,b)=>a-b);
  const q=p=>depths[Math.floor((depths.length-1)*p)];
  out.depthMm={median:q(.5),p90:q(.9),p95:q(.95),p99:q(.99),max:q(1),
               overPitch:depths.filter(d=>d>pack.pitch).length};
  return out;
}

async function main(root,out) {
  const result={};
  global.window=global;
  require(path.resolve(root,"media/pack.js"));
  for(const rig of ["iris","fumarole","meridian","fine"]){
    const file=path.resolve(root,rig==="fine"?"examples/fine/model.vxp":"data/asset-studio/"+rig+"/model.vxp");
    const variants=rig==="meridian"||rig==="fine"?["intact","rim","upper","breach"]:["intact"];
    for(const key of variants) {
      const damage=key==="intact"?undefined:DATA.states[rig==="fine"?100:200][key];
      const row=await audit(file,damage); result[rig+"-"+key]=row;
      console.log(rig,key,row.rays,row.both,row.depthMm.median,row.depthMm.p95,(100*row.depthMm.overPitch/row.both).toFixed(2));
    }
  }
  if(out)fs.writeFileSync(out,JSON.stringify(result,null,2)+"\n");
}
if(require.main===module)main(process.argv[2],process.argv[3]).catch(e=>{console.error(e);process.exitCode=1;});
module.exports={audit};

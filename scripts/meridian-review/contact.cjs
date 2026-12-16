"use strict";
// Replay the two wheel rays against the actual clipped sidecar triangles.
// All inputs use metres in the immutable rest frame; no camera is involved.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const Geometry = require("./geometry.js");

function firstDepth(data,x,y) {
  let z = Infinity;
  for (let i=0; i<data.length; i+=21) {
    const dx=x-data[i], dy=y-data[i+1];
    const ux=data[i+7]-data[i], uy=data[i+8]-data[i+1];
    const vx=data[i+14]-data[i], vy=data[i+15]-data[i+1];
    const area=ux*vy-vx*uy;
    if (Math.abs(area)<1e-10) continue;
    const u=(dx*vy-dy*vx)/area, v=(dy*ux-dx*uy)/area;
    if(u< -1e-6 || v< -1e-6 || u+v>1.000001) continue;
    z=Math.min(z,(1-u-v)*data[i+2]+u*data[i+9]+v*data[i+16]);
  }
  return Number.isFinite(z) ? Math.round(1000*z) : null;
}

function checkCells(shell, pitch) {
  for (let i=0;i<shell.length;i+=7) {
    for(let k=0;k<3;k++){
      const p=shell[i+k]*1000/pitch;
      assert.ok(Math.abs(p-Math.round(p))<1e-4, "F3 moved the cell plane");
    }
  }
}

async function audit(root) {
  const result=[];
  global.window=global;
  require(path.resolve(root,"media/pack.js"));
  for (const pitch of [200,100]) {
    const pack=await Geometry.unpack(DATA.packs[pitch]);
    const wheel=pack.groups[2];
    const states=DATA.states[pitch];
    const model=(mode, state)=>Geometry.build(pack,{mode,part:"wheel",slice:0},state).shell;
    const complete=model("mesh"), grid=model("voxels");
    checkCells(grid,pitch);
    for(const name of ["dent","chip","breach","rim","upper"]) {
      const current=states[name];
      // The reference scene is facing -X, upright, with its feet on row 80.
      const [wx,wy,wz]=current.at.map(n=>n+.5);
      const x=pack.nx*pack.m*.5+(208-wx)*.1, y=(wy-80)*.1;
      const z=pack.nz*pack.m*.5+(256-wz)*.1;
      const cell=wheel.cells.find(c=>c.key===current.contactCell);
      assert.ok(cell);
      assert.deepEqual(cell.xyz,[x,y,z].map(v=>Math.floor(v/pack.m)));
      assert.deepEqual(current.contactLocal,cell.xyz.map((v,k)=>v-wheel.lo[k]));
      const shell=model("mesh",current), cells=model("voxels",current);
      checkCells(cells,pitch);
      const values=[complete,grid,shell,cells].map(a=>firstDepth(a,x,y));
      const [visual,physical,afterMesh,afterCells]=values;
      assert.ok(visual!==null && physical!==null);
      assert.ok(Math.abs(visual-physical)<=pitch,"contact is more than one cell away");
      if(name==="dent") {
        assert.equal(physical,afterCells);
        assert.equal(grid.length,cells.length);
      }else{
        assert.ok(current.lost.includes(current.contactCell));
        assert.ok(afterCells===null || afterCells>physical);
        // Probe the same material line in local wheel space. In world
        // space the native tests also include translation and recoil.
        assert.equal(afterMesh,afterCells);
        if(name==="rim" || name==="upper") assert.equal(afterMesh,null);
      }
      result.push({pitch,name,contact:current.contactLocal, visual, physical, afterMesh, afterCells});
    }
  }
  return result;
}
if (require.main===module) audit(process.argv[2]).then(rows=>{
  for (const {pitch,name,visual,physical,afterMesh,afterCells} of rows) {
    console.log(pitch,name,visual,physical,afterMesh,afterCells);
  }
  if(process.argv[3])fs.writeFileSync(process.argv[3],JSON.stringify(rows,null,2)+"\n");
}).catch(e=>{ console.error(e);process.exitCode=1; });
module.exports={audit};

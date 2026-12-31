/* Display-only native relief. The original field, commands and site checks
 * remain in the coordinate system used by the Studio compiler. */
(function(root) {
  "use strict";
  const node=typeof module==="object"&&module.exports;
  const {sample}=node?require("./view.js"):root.StudioWorldView;
  function prepare(p,initial,decode) {
    const src=p.reliefView;
    if(!src||src.missing)return {project:p,display:s=>s};
    const [w,,d]=p.size, pitch=src.pitch,cell=Math.min(p.cell,pitch);
    const cols=w/cell,rows=d/cell,n=cols*rows;
    if(pitch!==16||w%pitch||d%pitch||w%cell||d%cell||n>2000000)
      throw Error("Неверные размеры обзора рельефа.");
    const raw=decode(src.data),count=(w/pitch)*(d/pitch);
    if(raw.length!==count*3)throw Error("Повреждены пробы рельефа.");
    const step={cols:w/pitch,rows:d/pitch,origin:[0,0],cell:pitch};
    const physical={heights:new Float32Array(count)};
    for(let i=0;i<count;i++)physical.heights[i]=raw[3*i]+256*raw[3*i+1];
    const [ox,oz]=p.origin,half=Math.floor(cell/2);
    const project={...p,origin:[0,0],cell,cols,rows};
    const aligned=!ox&&!oz&&cell===p.cell&&cols===p.cols&&rows===p.rows;
    const source=new Int32Array(n),fixed=new Float32Array(n);
    const material=new Uint8Array(n);
    // Every out-of-field location belongs to the context mesh. Within the
    // field keep only structural changes on the original reservation mask.
    // New locks from pond and river edits must never snap to an old sample.
    for(let z=half,i=0;z<d;z+=cell)for(let x=half;x<w;x+=cell,i++) {
      const u=Math.floor((x-ox)/p.cell),v=Math.floor((z-oz)/p.cell);
      const j=(u<0||v<0||u>=p.cols||v>=p.rows)?-1:v*p.cols+u;
      source[i]=j;
      if(j>=0&&!initial.protected[j])continue;
      const k=Math.floor(z/pitch)*step.cols+Math.floor(x/pitch);
      const y=cell===pitch?physical.heights[k]:sample(step,physical,x,z);
      if(j>=0&&Math.abs(initial.heightAt(x,z)-y)<.5)continue;
      source[i]=-1;
      fixed[i]=y;
      material[i]=raw[3*k+2];
    }
    function render(s) {
      const copy=(a,Type)=>aligned?a.slice():new Type(n);
      const out={...s,heights:copy(s.heights,Float32Array),materials:copy(s.materials,Uint8Array),
        grass:copy(s.grass,Uint8Array),protected:copy(s.protected,Uint8Array)};
      for(let i=0;i<n;i++) {
        const j=source[i];
        if(j<0) {
          out.heights[i]=fixed[i];
          out.materials[i]=material[i];
          out.grass[i]=0;
          out.protected[i]=1;
        } else if(!aligned) {
          out.heights[i]=s.heightAt((i%cols)*cell+half,Math.floor(i/cols)*cell+half);
          out.materials[i]=s.materials[j];
          out.grass[i]=s.grass[j];
          out.protected[i]=s.protected[j];
        }
      }
      // High-detail tiles and grass use the same displayed surface as the
      // coarse vertices near a fixed sample. Else retain all signed residuals.
      out.heightAt=(x,z)=>{
        if(x<0||z<0||x>=w||z>=d)return null;
        const i=Math.max(0,Math.floor((x-half)/cell)),j=Math.max(0,Math.floor((z-half)/cell));
        const q=i+j*cols,r=i+1<cols?1:0,t=j+1<rows?cols:0;
        if(source[q]<0||source[q+r]<0||source[q+t]<0||source[q+r+t]<0)
          return sample(project,out,x,z);
        return s.heightAt(x,z)??sample(project,out,x,z);
      };
      return out;
    }
    const first=render(initial);
    project.heights=first.heights;
    return {project,display:s=>s===initial?first:render(s)};
  }
  if(node)module.exports={prepare};
  else root.StudioReliefView={prepare};
})(typeof window==="object"?window:globalThis);

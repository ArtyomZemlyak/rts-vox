"use strict";
// First contacts in both directions. Compare depth in millimetres. Measure
// collision against actual occupied cells, independently of the display mesh.
const Rays = (() => {
  function bounds(n) {
    return [new Float64Array(n).fill(Infinity), new Float64Array(n).fill(-Infinity)];
  }
  function draw(buffer, axes, w, h, sample) {
    const [a,b,c]=axes, [lo,hi]=bounds(w*h);
    const pts=buffer.shell;
    // Scan the projected triangles, sampling at pixel centres so integer
    // voxel boundaries never need an arbitrary inside/outside convention.
    for(let i=0;i<pts.length;i+=21) {
      const x0=pts[i+a]/sample,y0=pts[i+b]/sample,z0=pts[i+c];
      const x1=pts[i+7+a]/sample,y1=pts[i+7+b]/sample,z1=pts[i+7+c];
      const x2=pts[i+14+a]/sample,y2=pts[i+14+b]/sample,z2=pts[i+14+c];
      const ux=x1-x0,uy=y1-y0,vx=x2-x0,vy=y2-y0;
      const det=ux*vy-uy*vx;
      if(Math.abs(det)<1e-8)continue;
      const left=Math.max(0,Math.floor(Math.min(x0,x1,x2))),right=Math.min(w,Math.ceil(Math.max(x0,x1,x2)));
      const top=Math.max(0,Math.floor(Math.min(y0,y1,y2))),bottom=Math.min(h,Math.ceil(Math.max(y0,y1,y2)));
      for(let y=top;y<bottom;y++){
        const dy=y+.5-y0;
        for(let x=left;x<right;x++){
          const dx=x+.5-x0;
          const u=(dx*vy-dy*vx)/det,v=(dy*ux-dx*uy)/det;
          if(u< -1e-6 || v< -1e-6 || u+v>1.000001)continue;
          const z=1000*(z0+u*(z1-z0)+v*(z2-z0)), index=y*w+x;
          if(z<lo[index])lo[index]=z;
          if(z>hi[index])hi[index]=z;
        }
      }
    }
    return [lo,hi];
  }

  function trace(pack, model, axes, samples, state) {
    const [a,b,c]=axes,size=[pack.nx,pack.ny,pack.nz];
    const cols=size[a],rows=size[b],w=cols*samples,h=rows*samples;
    const occupied=bounds(cols*rows);
    const lost=new Set(state?.lost);
    for(const g of pack.groups){
      for(const {xyz,key} of g.cells){
        if(lost.has(key))continue;
        const index=xyz[a]+cols*xyz[b];
        occupied[0][index]=Math.min(occupied[0][index],xyz[c]*pack.pitch);
        occupied[1][index]=Math.max(occupied[1][index],(xyz[c]+1)*pack.pitch);
      }
    }
    const visible=draw(model,axes,w,h,pack.m/samples);
    return {visible,occupied,cols,w,h};
  }
  return {draw,trace};
})();
if(typeof module!=="undefined") module.exports=Rays;

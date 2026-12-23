// Small-amplitude gravity waves on a fixed wet footprint. SI metres.
// Faces are stored only between two adjacent wet cells. Each face transports
// the same amount out of one cell and into its neighbour at every substep.
class LocalWaves {
  constructor(nx,nz,depth) {
    if (!Number.isInteger(nx)||!Number.isInteger(nz)||nx<2||nz<2||depth.length!==nx*nz)
      throw Error("Bad basin dimensions");
    this.nx=nx;
    this.nz=nz;
    this.depth=Float32Array.from(depth);
    const length=depth.length, cell=.1, gravity=9.81;
    const wet=[],src=[],dst=[],shore=[],edge=[];
    let maximum=0;
    for(let i=0;i<length;i++){
      const d=depth[i];
      if(!Number.isFinite(d)||d<0||d>26)throw Error("Invalid water depth");
      if(!d)continue;
      wet.push(i);
      maximum=Math.max(maximum,d);
      const x=i%nx;
      const links=[x>0?i-1:-1,x+1<nx?i+1:-1,i-nx,i+nx];
      for(const j of links){
        if(j<0||j>=length)continue;
        if(!depth[j]){shore.push(i);edge.push(j);continue}
        if(j>i){src.push(i);dst.push(j)}
      }
    }
    if(!maximum)throw Error("Empty lake");
    this.a=Uint32Array.from(src);
    this.b=Uint32Array.from(dst);
    this.wet=Uint32Array.from(wet);
    this.shore=Uint32Array.from(shore);
    this.edge=Uint32Array.from(edge);
    this.bank=Uint32Array.from(new Set(edge));
    this.substeps=Math.ceil(.05*Math.sqrt(2*gravity*maximum)/(cell*.84));
    this.dt=.05/this.substeps;
    this.c=this.dt/cell;
    this.tick=0;
    this.eta=new Float32Array(length);
    this.previous=new Float32Array(length);
    this.foam=new Float32Array(length);
    this.stain=new Float32Array(length);
    this.flux=new Float32Array(src.length);
    this.strength=new Float32Array(src.length);
    this.loss=new Float32Array(src.length);
    for(let k=0;k<src.length;k++){
      const left=depth[src[k]],right=depth[dst[k]];
      const h=2*left*right/(left+right);
      this.strength[k]=gravity*h*this.c;
      this.loss[k]=Math.exp(-this.dt*(.69+.22/(.14+h)));
    }
  }

  reset(){
    for(const a of [this.eta,this.previous,this.flux,this.foam,this.stain])a.fill(0);
    this.tick=0;
  }

  impact(x,z,boost=1){
    const nx=this.nx,nz=this.nz;
    if(!Number.isInteger(x)||!Number.isInteger(z)||x<0||z<0||x>=nx||z>=nz||!this.depth[x+nx*z])
      return false;
    if(!Number.isFinite(boost)||boost<0||boost>2)throw Error("Impact outside display range");
    // Constrain the impulse to a small wet neighbourhood. An unrelated
    // body of water on the far side of a thin wall receives no impulse.
    const center=x+nx*z, radius=8, visited=new Set([center]), queue=[center];
    for(let q=0;q<queue.length;q++){
      const i=queue[q],u=i%nx;
      for(const j of [u?i-1:-1,u+1<nx?i+1:-1,i-nx,i+nx]){
        if(!this.depth[j]||visited.has(j))continue;
        if((j%nx-x)**2+(Math.floor(j/nx)-z)**2>radius**2)continue;
        queue.push(j);visited.add(j);
      }
    }
    const weights=new Map();
    for(const i of queue){
      const offset2=(i%nx-x)**2+(Math.floor(i/nx)-z)**2;
      // The graph gates connectivity. Euclidean falloff avoids imprinting
      // the four-neighbour traversal as a diamond on the surface.
      const taper=1-offset2/(radius*radius);
      const weight=taper*taper*Math.exp(-offset2/9);
      weights.set(i,weight);
      this.foam[i]=Math.min(1,this.foam[i]+boost*weight*1.25);
    }
    // A pressure impulse changes face fluxes and creates no water.
    for(let k=0;k<this.a.length;k++){
      const i=this.a[k],j=this.b[k];
      if(weights.has(i)&&weights.has(j)){
        const amp=Math.min(.57,Math.min(this.depth[i],this.depth[j])*.36);
        this.flux[k]+=amp*boost*(weights.get(i)-weights.get(j));
      }
    }
    return true;
  }

  advance(){
    const {eta,flux,loss,a,b,strength,c,wet,shore,edge,foam,stain}=this;
    this.previous.set(eta);
    for(let s=0;s<this.substeps;s++){
      for(let f=0;f<a.length;f++){
        flux[f]=(flux[f]+strength[f]*(eta[a[f]]-eta[b[f]]))*loss[f];
      }
      for(let f=0;f<a.length;f++){
        const step=c*flux[f];
        eta[a[f]]-=step;
        eta[b[f]]+=step;
      }
    }
    for(let k=0;k<wet.length;k++){
      const i=wet[k];
      const speed=Math.abs(eta[i]-this.previous[i]);
      foam[i]=Math.max(foam[i]*.944,Math.min(1,(speed-.009)*19));
    }
    for(let k=0;k<this.bank.length;k++)stain[this.bank[k]]*=.993;
    for(let k=0;k<edge.length;k++){
      const i=shore[k],j=edge[k];
      const contact=Math.max(0,Math.min(1,eta[i]*90));
      stain[j]=Math.max(stain[j],contact);
      foam[i]=Math.max(foam[i],contact*.63);
    }
    this.tick++;
  }
}
if(typeof module!=="undefined") module.exports={LocalWaves};

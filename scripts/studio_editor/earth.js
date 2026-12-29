/* Display-only terrain for the oblique view. The editor keeps its integer
 * column map for placement, picking, painting, physics and export. */
"use strict";
function studioEarth(layout,textures={}) {
  const {side,cell}=layout;
  const clamp=(v,a,b)=>Math.max(a,Math.min(b,v));
  const mix=(a,b,t)=>a+(b-a)*t;
  const ease=t=>t*t*(3-2*t);
  const frac=t=>t-Math.floor(t);
  const size=512, stride=6;
  let previous=null, atlas=null, projected=new Float32Array(0);

  // Fixed world-space grain. Do not sample Math.random or camera coordinates.
  const tile=new Float32Array(256*256);
  let state=0x26e84d1;
  for(let i=0;i<tile.length;i++) {
    state=(Math.imul(state,1664525)+1013904223)>>>0;
    tile[i]=state/2147483648-1;
  }
  function noise(u,v) {
    const a=Math.floor(u),b=Math.floor(v),x=ease(u-a),y=ease(v-b);
    const x0=a&255,x1=(a+1)&255,y0=(b&255)*256,y1=((b+1)&255)*256;
    return mix(mix(tile[y0+x0],tile[y0+x1],x),mix(tile[y1+x0],tile[y1+x1],x),y);
  }

  // Use only the high-frequency luminance of the existing WPK3 colour mips.
  // The editor's sand tag carries stucco, so it supplies grain, never hue.
  function relief(tex) {
    const n=tex?.side;
    if(!Number.isInteger(n)||n<2||tex.rgba.length!==n*n*4) return null;
    const values=new Float32Array(n*n);
    let mean=0;
    for(let p=0;p<values.length;p++) {
      const i=p*4;
      mean+=values[p]=.22*tex.rgba[i]+.70*tex.rgba[i+1]+.08*tex.rgba[i+2];
    }
    mean/=values.length;
    // Strip broad light/dark patches from each tiled mip. A wrapped local
    // mean keeps the stone grain at the seam. Both passes run once per mip.
    const rowBlur=new Float32Array(values.length);
    const r=Math.max(1,n>>4),width=2*r+1,scale=Math.max(40,mean);
    for(let j=0;j<n;j++) {
      const row=j*n;
      let sum=0;
      for(let k=-r;k<=r;k++) sum+=values[row+(k+n)%n];
      for(let i=0;i<n;i++) {
        rowBlur[row+i]=sum/width;
        sum+=values[row+(i+r+1)%n]-values[row+(i+n-r)%n];
      }
    }
    for(let i=0;i<n;i++) {
      let sum=0;
      for(let k=-r;k<=r;k++) sum+=rowBlur[i+n*((k+n)%n)];
      for(let j=0;j<n;j++) {
        const p=i+n*j;
        values[p]=clamp((values[p]-mix(mean,sum/width,.91))/scale,-.37,.37);
        sum+=rowBlur[i+n*((j+r+1)%n)]-rowBlur[i+n*((j+n-r)%n)];
      }
    }
    return {n,values};
  }
  const stone=relief(textures.stone), grit=relief(textures.sand);
  function detail(src,x,z) {
    if(!src) return 0;
    const {values,n}=src;
    return values[Math.floor(frac(x)*n)+n*Math.floor(frac(z)*n)];
  }

  function materials(map) {
    if(previous===map) return atlas;
    const n=map.length, cells=new Float32Array(n*n*4);
    // RGB under a neutral sky and fraction of exposed rock.
    const colors={grass:[88,105,65,0],natural:[88,105,65,0],
      sand:[201,169,120,.06],rock:[109,119,129,1],ore:[142,121,101,.51]};
    for(let j=0;j<n;j++) for(let i=0;i<n;i++) {
      cells.set(colors[map[j][i][1]],(j*n+i)*4);
    }
    const top=new Uint8ClampedArray(size*size*4);
    const cuts=new Uint8ClampedArray(size*size*4);
    const warp=Math.min(7,cell*.26);
    for(let j=0,q=0;j<size;j++) for(let i=0;i<size;i++,q+=4) {
      const x=i*side/(size-1),z=j*side/(size-1);
      const broad=noise(.017*x,.017*z), patch=noise(.056*x+13,.056*z+17);
      const small=noise(.19*x+31,.19*z), sand=noise(.55*x,.55*z+23);
      const dx=noise(.083*x+.041*z,.087*z)*.65+small*.25+sand*.1;
      const dz=noise(.072*z-.031*x,.096*x+41)*.62+patch*.26-small*.12;
      // Perturb only the material blend. The underlying plan remains untouched.
      const u=clamp((x+warp*dx)/cell-.5,0,n-1),v=clamp((z+warp*dz)/cell-.5,0,n-1);
      const a=Math.floor(u),b=Math.floor(v),fx=ease(u-a),fy=ease(v-b);
      const p00=(a+b*n)*4,p10=p00+(a+1<n?4:0),row=b+1<n?n*4:0;
      const p01=p00+row,p11=p10+row;
      const mineral=mix(mix(cells[p00+3],cells[p10+3],fx),
                        mix(cells[p01+3],cells[p11+3],fx),fy);
      const grain=tile[(i&255)+256*(j&255)];
      // Bend the two stone projections independently in world coordinates.
      // Reuse the existing weather fields so the blend survives orbit/zoom.
      const sx=8*broad+3*patch+dx,sz=6*patch-4*broad+dz;
      const first=detail(stone,(x+.32*z+sx)/57,(z-.32*x+sz)/57);
      const second=detail(stone,(.73*x-.57*z-sz)/41,(.73*z+.57*x+sx)/41);
      const rock=mix(first,second,.5+.31*broad+.14*patch);
      const dust=detail(grit,(x-.41*z+sz)/36,(z+.41*x-sx)/36);
      const sun=1+.085*broad+.062*patch+.044*small+.034*sand+.042*grain
        +mix(.42*dust,.58*rock,mineral);
      const warm=patch*5+small*3;
      for(let c=0;c<3;c++) {
        const base=mix(mix(cells[p00+c],cells[p10+c],fx),mix(cells[p01+c],cells[p11+c],fx),fy);
        top[q+c]=base*sun+warm*(1-c);
      }
      top[q+3]=255;
      // Cross section at the workbench boundary, anchored in world height.
      const t=j/4, band=noise(x*.025,t*.9+small*.15);
      const sediment=1+band*.12+small*.054+grain*.05+rock*.46;
      cuts[q]=109*sediment;
      cuts[q+1]=101*sediment;
      cuts[q+2]=89*sediment;
      cuts[q+3]=255;
    }
    const micro=new Int8Array(128*128);
    for(let j=0;j<128;j++) for(let i=0;i<128;i++) {
      micro[i+j*128]=Math.round(9*tile[i+j*256]+21*detail(stone,i/128,j/128));
    }
    previous=map;
    atlas={top,cuts,micro};
    return atlas;
  }

  function bake(map,list,base) {
    const n=map.length, div=n<=16?8:n<=32?4:2;
    const pads=list.map(p=>{
      const [x,z]=p.at, [w,,d]=layout.model(p).size;
      return [x,z,x+w,z+d,layout.ground(map,x,z)-base];
    });
    function axis(k) {
      const knots=new Set();
      for(let i=0;i<=n*div;i++) knots.add(i*cell/div);
      // Support the full interior right up to the edge, including adjacent
      // pads with different levels. The inset is one tenth of a millimetre.
      for(const pad of pads) {
        knots.add(pad[k]+.001);
        knots.add(pad[k+2]-.001);
      }
      return [...knots].sort((a,b)=>a-b);
    }
    const xs=axis(0),zs=axis(1),nx=xs.length,nz=zs.length;
    const count=nx*nz, skirt=2*(nx+nz);
    const vertices=new Float32Array((count+skirt*2)*stride);
    const indices=new Uint32Array(((nx-1)*(nz-1)+skirt-4)*6);
    const scale=(size-1)/side;
    let end=0;
    function vertex(i,x,y,z,u,v,shade) {
      let q=i*stride;
      vertices[q++]=x; vertices[q++]=y; vertices[q++]=z;
      vertices[q++]=u; vertices[q++]=v; vertices[q]=shade;
    }
    function quad(a,b,c,d) {
      indices[end++]=a;indices[end++]=b;indices[end++]=c;
      indices[end++]=b;indices[end++]=d;indices[end++]=c;
    }
    for(let j=0;j<nz;j++) for(let i=0;i<nx;i++) {
      const x=xs[i],z=zs[j],id=j*nx+i;
      const u=clamp(x/cell-.5,0,n-1),v=clamp(z/cell-.5,0,n-1);
      const a=Math.floor(u),b=Math.floor(v),c=Math.min(n-1,a+1),d=Math.min(n-1,b+1);
      // Monotone interpolation through the authored cell centres. Offsets
      // vanish at every knot and cannot exceed the neighbouring heights.
      let tx=u-a,tz=v-b;
      tx=ease(tx+tx*(1-tx)*.58*noise(.063*x,.063*z));
      tz=ease(tz+tz*(1-tz)*.58*noise(.056*x+97,.056*z));
      const h=mix(mix(map[b][a][0],map[b][c][0],tx),
                  mix(map[d][a][0],map[d][c][0],tx),tz)-base;
      vertex(id,x,h,z,x*scale,z*scale,1);
      if(i+1<nx && j+1<nz) {
        if((i+j)&1) quad(id,id+1,id+nx,id+nx+1);
        else quad(id+1,id+nx+1,id,id+nx);
      }
    }
    for(const [x,z,X,Z,y] of pads) {
      for(let j=0;j<nz;j++) if(zs[j]>=z && zs[j]<=Z)
        for(let i=0;i<nx;i++) if(xs[i]>=x && xs[i]<=X)
          vertices[(j*nx+i)*stride+1]=y;
    }
    // A central normal and a concavity term under the same oblique sun
    // as the existing machinery. Split faces interpolate this irradiance.
    const level=p=>vertices[p*stride+1];
    for(let j=0;j<nz;j++) for(let i=0;i<nx;i++) {
      const id=j*nx+i,l=Math.max(0,i-1),r=Math.min(nx-1,i+1);
      const t=Math.max(0,j-1),b=Math.min(nz-1,j+1);
      const left=level(j*nx+l), right=level(j*nx+r), up=level(t*nx+i), down=level(b*nx+i);
      let dx=(right-left)/(xs[r]-xs[l]),dz=(down-up)/(zs[b]-zs[t]);
      // Stepped diagonals can give neighbouring steep faces alternating
      // dark lobes. Estimate the wider bank normal across three sections.
      // Do not modify any heights, flat interiors, receivers or silhouettes.
      const blend=Math.min(.69,.65*(Math.abs(dx)+Math.abs(dz)));
      if(blend>.1) {
        const span=Math.max(2,div>>1);
        const x0=Math.max(0,i-span),x1=Math.min(nx-1,i+span);
        const z0=Math.max(0,j-span),z1=Math.min(nz-1,j+span);
        const a=level(z0*nx+x0),c=level(z0*nx+x1);
        const d=level(z1*nx+x0),e=level(z1*nx+x1);
        const crossX=(c-a+e-d+2*(level(j*nx+x1)-level(j*nx+x0)))/(4*(xs[x1]-xs[x0]));
        const crossZ=(d-a+e-c+2*(level(z1*nx+i)-level(z0*nx+i)))/(4*(zs[z1]-zs[z0]));
        dx=mix(dx,crossX,blend);
        dz=mix(dz,crossZ,blend);
      }
      const ny=1/Math.sqrt(1+dx*dx+dz*dz);
      const diffuse=Math.max(0,(.79*dx+1-.51*dz)*ny*.731);
      const valley=Math.max(0,(left+right+up+down-4*level(id))/(cell/div));
      vertices[id*stride+5]=(.42+.22*ny+.5*diffuse)*(1-Math.min(.15,valley*.065));
    }
    const edge=end;
    let next=count;
    function wall(first,step,length,along,light) {
      for(let k=0;k<length;k++) {
        const id=first+k*step,o=id*stride;
        const x=vertices[o],y=vertices[o+1],z=vertices[o+2],u=(along?x:z)*scale;
        vertex(next,x,y,z,u,y*4,light);
        vertex(next+1,x,0,z,u,0,light*.58);
        if(k>0) quad(next-2,next,next-1,next+1);
        next+=2;
      }
    }
    wall(0,1,nx,true,.55);wall((nz-1)*nx,1,nx,true,.94);
    wall(0,nx,nz,false,1.02);wall(nx-1,nx,nz,false,.61);
    return {vertices,indices,edge,atlas:materials(map)};
  }

  // One indexed pass for both camera and the workbench's actual shadow map.
  // No vertex/triangle objects or texture lookups during shadow projection.
  function draw(buf,cam,mesh) {
    const {vertices:p,indices,edge,atlas:{top,cuts,micro}}=mesh;
    const {depth,pixels,owners,w,h}=buf;
    if(projected.length<p.length/2) projected=new Float32Array(p.length/2);
    const q=projected,{o,x,y,z}=cam;
    for(let i=0,j=0;i<p.length;i+=stride,j+=3) {
      const X=p[i],Y=p[i+1],Z=p[i+2];
      q[j]=o[0]+x[0]*X+y[0]*Y+z[0]*Z;
      q[j+1]=o[1]+x[1]*X+y[1]*Y+z[1]*Z;
      q[j+2]=o[2]+x[2]*X+y[2]*Y+z[2]*Z;
    }
    const zoom=pixels?cam.k*side/(size-1):0;
    const gain=clamp((zoom-1.4)*.45,0,1);
    for(let t=0;t<indices.length;t+=3) {
      const a=indices[t]*3,b=indices[t+1]*3,c=indices[t+2]*3;
      const ax=q[a],ay=q[a+1],bx=q[b],by=q[b+1],cx=q[c],cy=q[c+1];
      const l=Math.max(0,Math.ceil(Math.min(ax,bx,cx)-.50001));
      const r=Math.min(w-1,Math.floor(Math.max(ax,bx,cx)-.49999));
      if(l>r) continue;
      const start=Math.max(0,Math.ceil(Math.min(ay,by,cy)-.50001));
      const stop=Math.min(h-1,Math.floor(Math.max(ay,by,cy)-.49999));
      if(start>stop) continue;
      const ux=bx-ax,uy=by-ay,vx=cx-ax,vy=cy-ay,det=ux*vy-uy*vx;
      if(Math.abs(det)<1e-7) continue;
      const da=vy/det,db=-uy/det,Z=q[a+2],dZ=q[b+2]-Z,eZ=q[c+2]-Z;
      const A=a*2,B=b*2,C=c*2;
      const U=p[A+3],V=p[A+4],S=p[A+5],wall=t>=edge;
      const du=p[B+3]-U,dv=p[B+4]-V,ds=p[B+5]-S;
      const eu=p[C+3]-U,ev=p[C+4]-V,es=p[C+5]-S;
      const tex=wall?cuts:top;
      for(let j=start;j<=stop;j++) {
        let u=(l+.5-ax)*da-(j+.5-ay)*vx/det;
        let v=(l+.5-ax)*db+(j+.5-ay)*ux/det;
        for(let i=l,id=j*w+l;i<=r;i++,id++,u+=da,v+=db) {
          if(u<-.00001||v<-.00001||u+v>1.00001) continue;
          const d=Z+u*dZ+v*eZ;
          if(d<=depth[id]) continue;
          depth[id]=d;
          if(!pixels) continue;
          const s=clamp(U+u*du+v*eu,0,size-1.00001);
          const tv=V+u*dv+v*ev;
          const f=wall ? tv-(Math.floor(tv/size)*size) : clamp(tv,0,size-1.00001);
          const X=s|0,Y=f|0,dx=s-X,dy=f-Y;
          const row=(X+Y*size)*4, below=Y===size-1?X*4:row+size*4;
          const light=S+u*ds+v*es;
          const grit=gain>0 ? gain*micro[((s*4)&127)+128*((f*4)&127)] : 0;
          owners[id]=-2;
          const px=id*4;
          for(let k=0;k<3;k++) {
            const rgb=mix(mix(tex[row+k],tex[row+k+4],dx),
                          mix(tex[below+k],tex[below+k+4],dx),dy);
            pixels[px+k]=(rgb+grit)*light;
          }
          pixels[px+3]=255;
        }
      }
    }
  }
  return {bake,draw};
}
if(typeof module!=="undefined") module.exports=studioEarth;

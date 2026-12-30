/* Synchronous replay of scripts/studio_land.py. Field samples are row-major
 * XZ, numbers are integer dm. The UI owns history and placement commands. */
"use strict";
(function(host) {
  const patches=new WeakMap();
  const fields=new Set(["kind","points","radius","strength","delta","level","material"]);
  const kinds=new Set(["paint","grass","raise","lower","ridge","flatten","smooth","pond","river"]);
  const dry=new Set([0,6,7,8,10]);
  const clamp=(x,lo,hi)=>Math.min(hi,Math.max(lo,x));
  function requireLand(condition,message) {
    if(!condition) throw new Error(message);
  }
  function integer(v,lo,hi,title) {
    requireLand(Number.isSafeInteger(v)&&v>=lo&&v<=hi,title+" вне диапазона "+lo+"…"+hi+".");
    return v;
  }

  // ReliefPatch::sample uses signed bytes on nodes with a zero border.
  // They do not use the half-cell shift of the main heightfield.
  function decode(p) {
    const seen=patches.get(p);
    const x=p?.origin?.[0],z=p?.origin?.[1],w=p?.size?.[0],h=p?.size?.[1],c=p?.cell;
    if(seen && seen.src===p.offsets && seen.x===x && seen.z===z &&
       seen.w===w && seen.h===h && seen.c===c) return seen;
    requireLand(Number.isSafeInteger(x)&&Number.isSafeInteger(z)&&x>=0&&z>=0&&
      Number.isSafeInteger(w)&&Number.isSafeInteger(h)&&w>=3&&h>=3&&w*h<=2000000&&
      [1,2,4,8].includes(c)&&typeof p.offsets==="string"&&p.offsets.length===w*h*2&&
      /^[0-9a-f]+$/i.test(p.offsets),"Неверная сетка деталей рельефа.");
    const data=new Int8Array(w*h);
    for(let i=0;i<data.length;i++) {
      data[i]=parseInt(p.offsets.slice(i*2,i*2+2),16);
      if(data[i] && (i<w||i>=data.length-w||i%w===0||i%w===w-1))
        throw new Error("Край сетки деталей рельефа должен быть нулевым.");
    }
    const patch={x,z,w,h,c,u:x+(w-1)*c,v:z+(h-1)*c,data,src:p.offsets};
    patches.set(p,patch);
    return patch;
  }
  function offset(a,x,z) {
    for(let k=0;k<a.relief.length;k++) {
      const p=a.relief[k];
      if(x<=p.x||z<=p.z||x>=p.u||z>=p.v) continue;
      const {w,c,data}=p,dx=(x-p.x)%c,dz=(z-p.z)%c;
      const i=Math.floor((z-p.z)/c)*w+Math.floor((x-p.x)/c);
      const n=(data[i]*(c-dx)+data[i+1]*dx)*(c-dz)+(data[i+w]*(c-dx)+data[i+w+1]*dx)*dz;
      return Math.sign(n)*Math.floor((Math.abs(n)+Math.floor(c*c/2))/(c*c));
    }
    return 0;
  }
  function ground(a,x,z) {
    const {base,cols,rows,cell:c,half}=a;
    if(a.interpolated===false) return base[Math.floor(z/c)*cols+Math.floor(x/c)];
    const u=clamp(x-half,0,(cols-1)*c),v=clamp(z-half,0,(rows-1)*c);
    const dx=u%c,dz=v%c,i=Math.floor(u/c),j=Math.floor(v/c);
    const l=j*cols+i,r=l+(i+1<cols?1:0),s=j+1<rows?cols:0;
    const n=(base[l]*(c-dx)+base[r]*dx)*(c-dz)+(base[l+s]*(c-dx)+base[r+s]*dx)*dz;
    return Math.floor((n+Math.floor(c*c/2))/(c*c))+offset(a,x+a.ox,z+a.oz);
  }

  function distance(a,points,r) {
    const {cols,rows,cell:c,half}=a;
    let left=cols,top=rows,right=0,bottom=0;
    for(const [x,z] of points) {
      left=Math.min(left,Math.max(0,Math.floor((x-r)/c)));
      top=Math.min(top,Math.max(0,Math.floor((z-r)/c)));
      right=Math.max(right,Math.min(cols,Math.floor((x+r)/c)+1));
      bottom=Math.max(bottom,Math.min(rows,Math.floor((z+r)/c)+1));
    }
    const stride=right-left,dist=new Float64Array(stride*(bottom-top)).fill(Infinity);
    let [x0,z0]=points[0];
    for(const [x1,z1] of points) {
      const dx=x1-x0,dz=z1-z0,len=dx*dx+dz*dz;
      const first=Math.max(top,Math.ceil((Math.min(z0,z1)-r-half)/c));
      const last=Math.min(bottom-1,Math.floor((Math.max(z0,z1)+r-half)/c));
      const lo=Math.max(left,Math.ceil((Math.min(x0,x1)-r-half)/c));
      const hi=Math.min(right-1,Math.floor((Math.max(x0,x1)+r-half)/c));
      for(let j=first;j<=last;j++) {
        const z=j*c+half-z0;
        for(let i=lo,q=(j-top)*stride+lo-left;i<=hi;i++,q++) {
          const x=i*c+half-x0,dot=x*dx+z*dz,cross=x*dz-z*dx;
          const d=dot<=0?x*x+z*z:dot>=len?(x-dx)*(x-dx)+(z-dz)*(z-dz):cross*cross/len;
          if(d<dist[q]) dist[q]=d;
        }
      }
      x0=x1;z0=z1;
    }
    return {left,top,right,bottom,dist};
  }

  // Same snapped field, lattice hash and strike frame as studio_land._ridge.
  function jointSample(x,z,salt) {
    let h=Math.imul(x,0x9e3779b1)^Math.imul(z,0x85ebca77)^salt;
    h=Math.imul(h^(h>>>16),0x7feb352d);
    h=Math.imul(h^(h>>>15),0x846ca68b);
    return (h>>>16)/32768-1;
  }

  function strata(u,v,salt) {
    const i=Math.floor(u),j=Math.floor(v);
    let a=u-i,b=v-j;
    a=a*(.5+a*(1.5-a));
    b=b*(.5+b*(1.5-b));
    return (jointSample(i,j,salt)*(1-a)+jointSample(i+1,j,salt)*a)*(1-b)
          +(jointSample(i,j+1,salt)*(1-a)+jointSample(i+1,j+1,salt)*a)*b;
  }

  function strike(points) {
    let [l,t]=points[0],r=l,b=t;
    for(const [x,z] of points) {l=Math.min(l,x);t=Math.min(t,z);r=Math.max(r,x);b=Math.max(b,z);}
    const k=Number(b-t>r-l);
    let lo=points[0],hi=lo;
    for(const p of points) {
      if(p[k]<lo[k]||(p[k]===lo[k]&&p[1-k]<lo[1-k])) lo=p;
      if(p[k]>hi[k]||(p[k]===hi[k]&&p[1-k]>hi[1-k])) hi=p;
    }
    const x=hi[0]-lo[0],z=hi[1]-lo[1],len=Math.sqrt(x*x+z*z);
    return len?[x/len,z/len]:[.8,.6];
  }

  const sat=v=>clamp(v,0,1);
  const smooth=v=>{const t=sat(v);return t*t*(3-2*t);};
  const snap=v=>Math.floor(v*65536+.5)/65536;
  function ridge(grid,points,field,radius,strength,delta,material,grade,profile) {
    const [tx,tz]=strike(points);
    const {left,top,right,bottom,dist}=field;
    const {cols,cell,half,ceiling,locked,base,materials,ox,oz}=grid;
    const erosion=strength*.01,density=radius/cell,detail=sat((density-2)/6);
    const spacing=clamp(density*.31,1,4.3),stride=right-left;
    for(let j=top,k=0;j<bottom;j++) {
      const z=j*cell+half;
      for(let i=left,n=j*cols+left;i<right;i++,n++,k++) {
        if(locked[n]||dist[k]>=radius*radius) continue;
        const x=i*cell+half;
        const a=snap((x*tx+z*tz)/radius),b=snap((z*tx-x*tz)/radius);
        const d=snap(Math.sqrt(dist[k])/radius);
        const gx=dist[i+1<right?k+1:k]-dist[i>left?k-1:k];
        const gz=dist[j+1<bottom?k+stride:k]-dist[j>top?k-stride:k];
        const side=clamp(snap((gz*tx-gx*tz)/(4*cell*radius)),-d,d);
        const plate=strata(1.13*a+.31*b,.78*b-.16*a,0x164a81);
        const joint=strata(2.24*a-.57*b,1.41*b+.36*plate,0x63b08d);
        const lean=detail*(.156*plate+.082*joint),cross=side-lean;
        const radial=Math.sqrt(Math.max(0,d*d-side*side+cross*cross));
        const face=sat(.5+.5*cross/(radial+.085));
        const q=radial*(.84+.51*face-.17*joint);
        const crest=.81+.22*plate+.126*joint;
        const rib=strata(spacing*(a+.22*b)+.51*joint,1.23*b+.19*a,0xd55e31);
        const bed=strata(1.54*a+.81*b,spacing*b-.76*a+.41*rib,0x1f6733);
        const lip=.28+.17*joint+.085*bed+.055*rib;
        const edge=smooth((q-lip)/(.16-.07*detail));
        const wall=detail*(.055+.185*face)*edge;
        let core=crest*(1-.91*q)-wall+detail*(.073*bed+.067*rib);
        const apron=(.96-q)*(.43+.11*joint+.05*bed);
        const fracture=sat(1-Math.abs(joint)*3.5);
        const gully=sat(1-Math.abs(rib)*(4.6-2*sat(q)));
        const fork=sat(1-Math.abs(rib+.42*bed+.18)*5.2);
        const cut=Math.max(gully,.65*fork)*smooth((q+.015)/.29);
        const erosionDepth=detail*erosion*(.26*(fracture*fracture)+.33*cut);
        let rock=Math.max(core,apron)*(1-erosionDepth);
        const fan=detail*erosion*.068*cut*sat(1-Math.abs(q-.68)*4.5);
        if(profile==="alpine") {
          const phase=1.12*a+.29*plate+.17*joint+.51*cross;
          const gap=Math.abs(phase-Math.floor(phase+.5));
          const branch=phase-.87*Math.max(0,q-.23);
          const forkGap=Math.abs(branch-Math.floor(branch+.5));
          const distance=Math.min(gap,forkGap+.047);
          const buttress=sat(1-4.35*distance);
          const saddle=.69+.32*sat(1-2*gap)+.096*plate;
          const crestline=saddle-(1.31+.51*face)*q;
          const spur=.77-1.04*q-1.47*distance+.079*bed;
          core=Math.max(crestline,spur)-.112*wall;
          const bowl=smooth((q-.06)/.21)*smooth((.81-q)/.26)*(1-buttress);
          rock=Math.max(core,apron*.76+.097*buttress);
          rock*=1-detail*erosion*(.34*bowl+.19*cut+.091*fracture);
        } else if(profile==="mesa") {
          const split=q-.17*plate-.073*bed+.12*erosion*cut;
          const cap=smooth((split-.22)/.105);
          const bench=smooth((split-.51)/.126);
          core=.91+.075*plate+.04*joint-.19*q-.34*cap-.31*bench;
          rock=Math.max(core,apron*.74)*(1-erosionDepth*.52);
        }
        const relief=sat((rock+fan)*smooth((1-d)/.31));
        const room=ceiling-base[n],detailY=grid.relief.length?offset(grid,x+ox,z+oz):0;
        const rawRise=Math.min(Math.floor(snap(relief)*delta+.5),room,Math.max(0,room-detailY));
        const rise=tie(grade,n,base[n],base[n]+rawRise)-base[n];
        base[n]+=rise;
        const exposure=snap(core-.32-.24*erosion*cut+.13*bed+.12*face-.16*fracture);
        if(rise>0&&rise*5>=delta&&exposure>0) materials[n]=material;
      }
    }
  }

  // studio_land._natural. Squared distance has Laplacian two along a
  // straight reach. Deviations identify the cut and depositional banks.
  function natural(a,cmd,material,field,owner) {
    const {left,top,right,bottom,dist}=field;
    const {cols,cell,half,ceiling,locked,base,materials,ox,oz,labels}=a;
    const {radius,delta:depth,level}=cmd;
    const span=right-left,step=Math.floor((radius+half)/cell);
    const limit=Math.ceil(165*radius/100)+4*cell;
    for(let j=top,k=0;j<bottom;j++) {
      const z0=j*cell+half;
      for(let i=left,n=j*cols+left;i<right;i++,n++,k++) {
        const centre=dist[k];
        if(centre>limit*limit) continue;
        const sides=dist[k-Math.min(i-left,step)]+dist[k+Math.min(right-1-i,step)]
          +dist[k-Math.min(j-top,step)*span]+dist[k+Math.min(bottom-1-j,step)*span];
        const interior=i-left>=step && j-top>=step && i+step<right && j+step<bottom;
        const bend=interior?snap(clamp((sides-4*centre)/(2*(step*cell)**2)-1,-1,1)):0;
        const x0=i*cell+half,x=x0/radius,z=z0/radius;
        const run=strata(.21*x+.07*z,.22*z-.08*x,0x4ef8c7);
        const seam=strata(.54*x-.17*z,.48*z+.22*x,0xe3ac18);
        const grain=strata(1.13*x+.17*z,.91*z-.45*x,0x33c56f);
        const cove=smooth((seam+.52*run-.28)/.46);
        const profile=.93+.61*run+.29*seam+.13*grain+.36*bend+.24*cove-.50*smooth((bend-.6)/.4);
        const width=Math.max(cell,snap(radius*clamp(profile,.65+.22*sat(-bend),1.65)));
        const distance=snap(Math.sqrt(centre)),gap=distance-width;
        if(gap<=1.5*cell) {
          requireLand(!locked[n],"Водоём или берег заходит на защищённую территорию.");
          requireLand(!labels[n],"Берега пересекаются. Объедините русло одним мазком.");
        }
        if(gap>=3.5*cell||locked[n]||labels[n]) continue;
        const beach=snap(sat(.27-.90*bend+.74*seam-.16*run));
        const ledge=snap(sat(.16+.87*bend-.62*seam+.22*grain));
        const t=sat((distance-.36*cell)/(width-.36*cell));
        const section=1-t*t+(.36*ledge-.52*beach)*t*t*(1-t);
        const f=distance/width;
        const bar=snap(smooth((width/cell-4)/2)*smooth((beach-.52)/.29)
          *smooth((f-.26)/.12)*smooth((.69-f)/.13));
        const bed=Math.max(-depth*section,-depth+(depth+1)*bar);
        const old=base[n],extra=offset(a,x0+ox,z0+oz);
        const rock=clamp(old+extra-level-2,0,.65*cell);
        const rim=Math.min(2,gap/cell*(2.1-1.24*beach+ledge))+rock*ledge*sat(gap/cell);
        const rise=gap<0?bed:rim,blend=1-smooth((gap/cell-1.5)/2);
        const next=Math.floor(snap(old+(level+rise-extra-old)*blend)+.5);
        requireLand(next>=1&&next<=ceiling,"Высота дна или берега выходит за пределы карты.");
        base[n]=next;
        if(gap<=1.5*cell) labels[n]=owner;
        if(gap<=snap(cell*(.36+1.72*beach+1.22*ledge+.36*grain))) {
          const edge=gap>=-cell,sand=(edge&&beach>=.54)||bar>=.45;
          materials[n]=sand?10:edge&&ledge>=.56?6:edge?0:material;
        }
      }
    }
  }

  // Octile distance in 1/256 dm. See studio_land._setback. Keep one
  // field per replay, since a new history may protect different anchors.
  function setback({locked,cols,rows,cell,original}) {
    if(!locked.some(Boolean)) return false;
    const dist=new Int32Array(locked.length),far=1<<21;
    for(let j=0;j<rows;j++) {
      const start=j*cols,end=start+cols;
      let d=far;
      for(let n=start;n<end;n++) {
        d=locked[n]?0:Math.min(far,d+256);
        dist[n]=d;
      }
      d=far;
      for(let n=end-1;n>=start;n--) {
        d=Math.min(dist[n],d+256);
        dist[n]=d;
      }
    }
    for(const step of [cols,-cols]) {
      for(let row=step>0?cols:dist.length-2*cols;row>=0&&row<dist.length;row+=step) {
        for(let x=0;x<cols;x++) {
          const n=row+x,p=n-step;
          dist[n]=Math.min(dist[n],dist[p]+256,x?dist[p-1]+362:far,
                           x+1<cols?dist[p+1]+362:far);
        }
      }
    }
    for(let n=0;n<dist.length;n++) dist[n]=Math.max(0,dist[n]-128)*cell;
    return {dist,original};
  }

  function tie(grade,n,before,proposed) {
    if(!grade) return proposed;
    const delta=proposed-grade.original[n],gap=512*Math.abs(delta)-grade.dist[n];
    if(gap<=0) return proposed;
    const denom=4*256*256*Math.abs(delta);
    const penalty=Math.floor((gap*gap+denom/2)/denom);
    return clamp(proposed-Math.sign(delta)*penalty,Math.min(before,proposed),Math.max(before,proposed));
  }

  function stroke(a,cmd,basins) {
    const kind=cmd?.kind,riverbank=cmd!=null&&Object.prototype.hasOwnProperty.call(cmd,"bank");
    const soft=cmd!=null&&Object.prototype.hasOwnProperty.call(cmd,"edge");
    const profile=cmd!=null&&Object.prototype.hasOwnProperty.call(cmd,"profile");
    if(profile) requireLand(kind==="ridge"&&["alpine","mesa"].includes(cmd.profile),
                            "Проверьте профиль хребта.");
    if(soft) requireLand(["raise","lower","flatten","smooth","ridge"].includes(kind)&&cmd.edge==="soft",
                         "Проверьте режим сопряжения рельефа.");
    if(riverbank) requireLand(kind==="river"&&cmd.bank==="natural","Проверьте режим берегов реки.");
    if(kind==="place"||kind==="forest") return;
    requireLand(kinds.has(kind)&&Object.keys(cmd).every(k=>fields.has(k)||(riverbank&&k==="bank")||(soft&&k==="edge")||(profile&&k==="profile")),
                "Неизвестный инструмент или параметр кисти.");
    const water=kind==="pond"||kind==="river";
    const {cell:c,half,base,cols,rows,ceiling,materials,grass,locked}=a;
    const radius=integer(cmd.radius,water?c:1,2147483647,"Радиус, дм");
    const strength=integer(cmd.strength===undefined?100:cmd.strength,kind==="grass"?0:1,100,"Сила кисти");
    if(water||kind==="raise"||kind==="lower"||kind==="ridge") integer(cmd.delta,1,4095,"Шаг, дм");
    if(water||kind==="flatten") integer(cmd.level,1,ceiling,"Уровень, дм");
    if(water) requireLand(cmd.delta<cmd.level&&cmd.level<=ceiling-2,
                          "Не хватает высоты для дна или берега.");
    const material=cmd.material===undefined?(water?10:kind==="ridge"?6:undefined):cmd.material;
    if(water||kind==="paint"||kind==="ridge") requireLand(dry.has(material),"Неизвестное покрытие грунта.");
    requireLand(Array.isArray(cmd.points)&&cmd.points.length>0,"Кисти нужны точки на карте.");
    const points=cmd.points.map(p=>{
      requireLand(Array.isArray(p)&&p.length===2,"Укажите две координаты точки.");
      return [integer(p[0],a.ox,a.ox+a.width-1,"X")-a.ox,integer(p[1],a.oz,a.oz+a.height-1,"Z")-a.oz];
    });
    if(kind==="river") requireLand(points.some(p=>p[0]!==points[0][0]||p[1]!==points[0][1]),
                                  "Нужны хотя бы две разные точки русла.");
    if(soft&&a.grade===undefined) a.grade=setback(a);
    const grade=soft&&a.grade;
    if(kind==="ridge") return ridge(a,points,distance(a,points,radius+c),radius,strength,cmd.delta,material,grade,cmd.profile);
    const reach=riverbank?Math.ceil(165*radius/100)+4*c+Math.floor((radius+half)/c)*c:
      water?Math.ceil(12*radius/10)+4*c:radius;
    const field=distance(a,points,reach);
    const {left,top,right,bottom,dist}=field;
    const owner=water?basins.push({left,top,right,bottom,points,level:cmd.level}):0;
    if(water && !a.labels) a.labels=new Int32Array(base.length);
    if(riverbank) return natural(a,cmd,material,field,owner);
    const smoothed=kind==="smooth"?new Int32Array(dist.length):null;
    const rr=radius*radius;
    for(let j=top,k=0;j<bottom;j++) {
      const z=j*c+half;
      for(let i=left,n=j*cols+left;i<right;i++,n++,k++) {
        const d=dist[k],x=i*c+half,h=base[n];
        if(water) {
          if(d>reach*reach) continue;
          const X=(x-points[0][0])/radius,Z=(z-points[0][1])/radius;
          const shape=.07*Math.sin(2.3*(X+.57*Z))+.04*Math.sin(3.6*(Z-.62*X));
          const q=Math.max(0,Math.sqrt(d)-radius*shape)-radius;
          if(q<=1.5*c) {
            requireLand(!locked[n],"Водоём или берег заходит на защищённую территорию.");
            requireLand(!a.labels[n],"Берега пересекаются. Объедините русло одним мазком.");
          }
          if(q>=3.5*c||locked[n]||a.labels[n]) continue;
          const t=clamp((q/c-1.5)/2,0,1),blend=1-t*t*(3-2*t);
          const f=(q+radius)/radius,rise=q<0?-cmd.delta*(1-f*f):Math.min(2,2*q/c);
          const goal=cmd.level+rise-offset(a,x+a.ox,z+a.oz);
          const next=Math.floor(h+(goal-h)*blend+.5);
          requireLand(next>=1&&next<=ceiling,"Высота дна или берега выходит за пределы карты.");
          base[n]=next;
          if(q<=.75*c) materials[n]=material;
          if(q<=1.5*c) a.labels[n]=owner;
          continue;
        }
        if(d>rr||locked[n]) continue;
        if(kind==="paint") materials[n]=material;
        else if(kind==="grass") grass[n]=strength||255;
        else if(kind==="raise"||kind==="lower") {
          const step=Math.max(1,Math.floor((rr-d)*cmd.delta*strength/(100*rr)));
          base[n]=tie(grade,n,h,clamp(h+(kind==="raise"?step:-step),1,ceiling));
        } else if(kind==="smooth") {
          let sum=h,count=1;
          if(i>0) {sum+=base[n-1];count++;}
          if(i+1<cols) {sum+=base[n+1];count++;}
          if(j>0) {sum+=base[n-cols];count++;}
          if(j+1<rows) {sum+=base[n+cols];count++;}
          smoothed[k]=tie(grade,n,h,Math.floor((h*(100-strength)+Math.floor(sum/count)*strength)/100));
        } else {
          const target=cmd.level-offset(a,x+a.ox,z+a.oz);
          base[n]=tie(grade,n,h,clamp(Math.floor((h*(100-strength)+target*strength)/100),1,ceiling));
        }
      }
    }
    if(smoothed) {
      for(let j=top,k=0;j<bottom;j++) for(let i=left;i<right;i++,k++)
        if(smoothed[k]) base[j*cols+i]=smoothed[k];
    }
  }

  // Same clipped rectangles and split order as studio_land._tiles. Nothing
  // expands to a full world-voxel grid, even for a long diagonal river.
  function tiles(a,owner,left,top,right,bottom,emit) {
    let x=right,z=bottom,u=left,w=top,n=0;
    for(let j=top;j<bottom;j++) for(let i=left;i<right;i++) {
      if(a.labels[j*a.cols+i]!==owner) continue;
      n++;x=Math.min(x,i);z=Math.min(z,j);u=Math.max(u,i+1);w=Math.max(w,j+1);
    }
    if(!n) return;
    const size=(u-x)*(w-z),c=a.cell,area=size*c*c;
    if(area<=512*512&&(area<=128*128||n/size>=.40)) emit(x*c,z*c,u*c,w*c);
    else if(u-x>=w-z) {
      const m=Math.floor((x+u)/2);
      tiles(a,owner,x,z,m,w,emit);tiles(a,owner,m,z,u,w,emit);
    } else {
      const m=Math.floor((z+w)/2);
      tiles(a,owner,x,z,u,m,emit);tiles(a,owner,x,m,u,w,emit);
    }
  }

  function connected(rows,points) {
    const parent=[];
    function root(i) {
      while(parent[i]!==i) {
        parent[i]=parent[parent[i]];
        i=parent[i];
      }
      return i;
    }
    let above=[],last=-2;
    for(const z of Array.from(rows.keys()).sort((a,b)=>a-b)) {
      if(z!==last+1) above=[];
      const line=[];
      for(const [x,u] of rows.get(z).sort((a,b)=>a[0]-b[0])) {
        if(line.length&&line[line.length-1][1]===x) line[line.length-1][1]=u;
        else {line.push([x,u,parent.length]);parent.push(parent.length);}
      }
      let k=0;
      for(const [x,u,id] of line) {
        while(k<above.length&&above[k][1]<=x) k++;
        for(let p=k;p<above.length&&above[p][0]<u;p++) parent[root(above[p][2])]=root(id);
      }
      above=line;last=z;
    }
    requireLand(parent.length&&parent.every((_,i)=>root(i)===root(0)),
                "Рельеф разделяет водоём или оставляет его сухим.");
    for(const [x,z] of points) requireLand(rows.get(z)?.some(([l,r])=>l<=x&&x<r),
                                         "Одна из точек русла оказалась на суше.");
  }

  function layer(tile,left,top,right,bottom,start,stop) {
    const {depth,stride}=tile;
    let x=right,z=bottom,u=left,w=top,end=start,volume=0;
    for(let j=top;j<bottom;j++) {
      let first=right,last=left;
      for(let i=left,k=(j-tile.z)*stride+left-tile.x;i<right;i++,k++) {
        const d=Math.min(stop,depth[k]);
        if(d<=start) continue;
        first=Math.min(first,i);last=i+1;
        end=Math.max(end,d);volume+=d-start;
      }
      if(first<last) {
        x=Math.min(first,x);u=Math.max(last,u);z=Math.min(j,z);w=j+1;
      }
    }
    let blocked=false;
    for(let j=z;j<w&&!blocked;j++) {
      for(let i=x,k=(j-tile.z)*stride+x-tile.x;i<u;i++,k++) {
        if(depth[k]<0) {blocked=true;break;}
      }
    }
    return {tile,x,z,u,w,start,end,volume,blocked,cost:(u-x)*(w-z)*(end-start)};
  }

  function split(item) {
    const {tile,x,z,u,w,start,end}=item;
    let best=Infinity,result;
    function consider(a,b) {
      const cost=a.cost+b.cost;
      if(cost<best) {best=cost;result=[a,b];}
    }
    if(u>x+1) {
      const m=Math.floor((x+u)/2);
      consider(layer(tile,x,z,m,w,start,end),layer(tile,m,z,u,w,start,end));
    }
    if(w>z+1) {
      const m=Math.floor((z+w)/2);
      consider(layer(tile,x,z,u,m,start,end),layer(tile,x,m,u,w,start,end));
    }
    if(!item.blocked&&end>start+1) {
      const m=Math.floor((start+end)/2);
      consider(layer(tile,x,z,u,w,start,m),layer(tile,x,z,u,w,m,end));
    }
    requireLand(result,"Не удалось разделить блоки воды.");
    return result;
  }

  function higher(a,b) {
    if(a.blocked!==b.blocked) return a.blocked;
    const d=(a.cost-a.volume)-(b.cost-b.volume);
    return d?d>0:a.order<b.order;
  }
  function pack(a,basins) {
    const queue=[];
    let volume=0,total=0,serial=0;
    function push(p) {
      total+=p.cost;p.order=serial++;
      let i=queue.length;
      while(i>0) {
        const j=(i-1)>>1;
        if(!higher(p,queue[j])) break;
        queue[i]=queue[j];i=j;
      }
      queue[i]=p;
    }
    function pop() {
      const item=queue[0],tail=queue.pop();
      total-=item.cost;
      if(queue.length) {
        let i=0;
        for(;;) {
          let j=2*i+1;
          if(j>=queue.length) break;
          if(j+1<queue.length&&higher(queue[j+1],queue[j])) j++;
          if(!higher(queue[j],tail)) break;
          queue[i]=queue[j];i=j;
        }
        queue[i]=tail;
      }
      return item;
    }
    for(let index=0;index<basins.length;index++) {
      const owner=index+1,rows=new Map();
      const {left,top,right,bottom,level,points}=basins[index];
      tiles(a,owner,left,top,right,bottom,(x,z,u,w)=>{
        u=Math.min(u,a.width);w=Math.min(w,a.height);
        const l=Math.max(0,x-1),t=Math.max(0,z-1);
        const r=Math.min(a.width,u+1),b=Math.min(a.height,w+1),pitch=r-l;
        const depth=new Int32Array((u-x)*(w-z)), flags=new Uint8Array(pitch*(b-t));
        let active=false;
        // Keep a one-voxel halo across tile boundaries. A wet face against
        // a lower unowned column leaks even when hidden inside an island.
        for(let j=t,k=0;j<b;j++) {
          const row=Math.floor(j/a.cell)*a.cols;
          let begin=-1;
          for(let i=l;i<r;i++,k++) {
            const y=ground(a,i,j),inside=a.labels[row+Math.floor(i/a.cell)]===owner;
            const wet=inside&&y<level;
            if(wet&&(i===0||j===0||i===a.width-1||j===a.height-1||y<=0))
              throw new Error("Вода выходит за границу карты.");
            flags[k]=wet?1:y<level?2:0;
            if((i>l&&flags[k]+flags[k-1]===3)||(j>t&&flags[k]+flags[k-pitch]===3))
              throw new Error("Вода уйдёт через разрыв берега.");
            if(j<z||j>=w||i<x||i>=u) continue;
            depth[(j-z)*(u-x)+i-x]=inside?Math.max(0,level-y):-1;
            if(wet&&begin<0) begin=i;
            if(begin>=0&&(!wet||i===u-1)) {
              if(!rows.has(j)) rows.set(j,[]);
              rows.get(j).push([begin,wet?i+1:i]);
              begin=-1;active=true;
            }
          }
        }
        if(!active) return;
        const p=layer({depth,stride:u-x,x,z,level},x,z,u,w,0,level);
        volume+=p.volume;
        requireLand(volume<=a.waterBudget,"Превышен доступный объём воды. Уменьшите глубину или длину русла.");
        push(p);
        requireLand(queue.length<=a.blockBudget,"Недостаточно свободных блоков для воды.");
      });
      connected(rows,points);
    }
    while(queue.length&&(queue[0].blocked||total>a.waterBudget)) {
      requireLand(queue.length<a.blockBudget,"Для этого объёма воды требуется больше свободных блоков.");
      const [first,second]=split(pop());
      push(first);push(second);
    }
    return queue.map(p=>[p.x+a.ox,p.tile.level-p.end,p.z+a.oz,p.u+a.ox,p.tile.level-p.start,
                         p.w+a.oz,11]).sort((a,b)=>a[1]-b[1]||a[2]-b[2]||a[0]-b[0]);
  }

  const centres=new WeakMap();
  function centreOffsets(project,a) {
    if(!a.relief.length) return null;
    const old=centres.get(project);
    if(old&&old.ox===a.ox&&old.oz===a.oz&&old.cell===a.cell&&old.cols===a.cols&&old.rows===a.rows&&
       old.list.length===a.relief.length&&old.list.every((p,i)=>p===a.relief[i])) return old.offsets;
    const {cell,half,cols,rows,ox,oz}=a;
    const offsets=new Int8Array(cols*rows);
    for(const p of a.relief) {
      const top=Math.max(0,Math.floor((p.z-oz)/cell)),bottom=Math.min(rows,Math.ceil((p.v-oz)/cell));
      const left=Math.max(0,Math.floor((p.x-ox)/cell)),right=Math.min(cols,Math.ceil((p.u-ox)/cell));
      for(let j=top;j<bottom;j++) for(let i=left;i<right;i++)
        offsets[j*cols+i]=offset(a,i*cell+half+ox,j*cell+half+oz);
    }
    centres.set(project,{cell,cols,rows,ox,oz,offsets,list:a.relief});
    return offsets;
  }

  function apply(state,project,commands) {
    requireLand(state&&project&&Array.isArray(commands)&&Array.isArray(project.size)&&
      project.size.length===3&&Array.isArray(project.origin)&&project.origin.length===2,
      "Нужны размеры, начало карты и список действий.");
    const {cols,rows,cell,size}=project;
    integer(cell,2,64,"Шаг сетки");
    integer(cols,1,2000000,"Ширина сетки");integer(rows,1,2000000,"Длина сетки");
    const n=integer(cols*rows,1,2000000,"Число отсчётов");
    const dx=integer(size[0],1,2147483647,"Ширина карты"),dz=integer(size[2],1,2147483647,"Длина карты");
    const ceiling=Math.min(4095,integer(size[1],2,2147483647,"Потолок")-1);
    const ox=integer(project.origin[0],0,dx-1,"Начало по X"),oz=integer(project.origin[1],0,dz-1,"Начало по Z");
    requireLand(ox+(cols-1)*cell<dx&&oz+(rows-1)*cell<dz,"Сетка выходит за пределы карты.");
    const grids=[state.base,state.heights,state.materials,state.grass,state.protected];
    const types=[Int32Array,Float32Array,Uint8Array,Uint8Array,Uint8Array];
    requireLand(grids.every((v,i)=>v instanceof types[i]&&v.length===n)&&
      Array.isArray(state.water)&&Array.isArray(project.relief??[]),"Неверные слои карты.");
    for(let i=1;i<grids.length;i++) for(let j=0;j<i;j++) {
      const x=grids[i],y=grids[j];
      requireLand(x.buffer!==y.buffer||x.byteOffset>=y.byteOffset+y.byteLength||
        y.byteOffset>=x.byteOffset+x.byteLength,"Слои карты должны занимать разные области памяти.");
    }
    for(let i=0;i<n;i++) {
      if(state.base[i]<1||state.base[i]>ceiling||!dry.has(state.materials[i])||
         (state.grass[i]>100&&state.grass[i]!==255)) throw new Error("Некорректный исходный отсчёт карты.");
    }
    const a={cols,rows,cell,half:Math.floor(cell/2),ceiling,ox,oz,
      width:Math.min(cols*cell,dx-ox),height:Math.min(rows*cell,dz-oz),
      original:state.base,base:state.base.slice(),materials:state.materials.slice(),grass:state.grass.slice(),
      locked:state.protected,relief:(project.relief??[]).map(decode),
      waterBudget:integer(project.waterBudget,0,Number.MAX_SAFE_INTEGER,"Остаток объёма воды"),
      blockBudget:integer(project.blockBudget,0,Number.MAX_SAFE_INTEGER,"Остаток блоков")};
    const basins=[];
    for(let i=0;i<commands.length;i++) {
      try {stroke(a,commands[i],basins);}
      catch(error) {throw new Error("Действие №"+(i+1)+". "+error.message);}
    }
    const boxes=pack(a,basins),extra=centreOffsets(project,a);
    // Publish only after verifying every basin on the final terrain.
    for(const box of boxes) state.water.push(box);
    state.base.set(a.base);state.materials.set(a.materials);state.grass.set(a.grass);
    if(extra) {
      for(let i=0;i<n;i++) state.heights[i]=a.base[i]+extra[i];
    } else state.heights.set(a.base);
    return state;
  }

  // World XZ in dm. Like RangeHeightfield::height this reads integer base
  // samples, not centre elevations that already contain the residual.
  function sampler(state,project) {
    const {cols,rows,cell,size,origin:[ox,oz],interpolated}=project;
    const a={base:state.base,cols,rows,cell,half:Math.floor(cell/2),ox,oz,interpolated,
             relief:(project.relief??[]).map(decode)};
    const u=Math.min(size[0],ox+cols*cell),w=Math.min(size[2],oz+rows*cell);
    return (x,z)=>x>=ox&&z>=oz&&x<u&&z<w?ground(a,x-ox,z-oz):null;
  }

  const api={apply,sampler};
  if(host) host.StudioWorldLand=api;
  if(typeof module!=="undefined"&&module.exports) module.exports=api;
})(typeof window==="undefined"?null:window);

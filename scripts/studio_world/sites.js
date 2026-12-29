/* World-space placement. Mirrors studio_sites.py and field_parts.stamp. */
"use strict";
(function(host) {
  const auto=new Set(["stone","deck","wall_plain","hangar","masonry","zinc","window","door","frame","rail","pier","pine"]);
  const profile=/^((?:crag|shore|arc|fab)_[a-z0-9_]+_q)([0-3])$/;
  const int=(v,l,h)=>Number.isSafeInteger(v)&&v>=l&&v<=h;
  function check(ok,message) {
    if(!ok) throw new Error(message);
  }
  function turn(owner,yaw) {
    if(owner==null||!yaw||auto.has(owner)) return owner;
    const m=profile.exec(owner);
    check(m,"У профиля нет поворота.");
    return m[1]+((Number(m[2])+yaw)%4);
  }
  function stamp(asset,x,z,y,yaw=0,scale=1) {
    check([x,z,y].every(Number.isSafeInteger)&&int(yaw,0,3)&&int(scale,1,3),
          "Проверьте координаты, размер и поворот.");
    const [width,,depth]=asset.size;
    const ox=x-Math.floor((yaw%2?depth:width)*scale/2);
    const oz=z-Math.floor((yaw%2?width:depth)*scale/2);
    return asset.items.map(([a,b,c,u,v,w,material,owner])=>{
      let d=depth,span=width;
      for(let i=0;i<yaw;i++) {
        [a,c,u,w]=[d-w,a,d-c,u];
        [d,span]=[span,d];
      }
      return [ox+a*scale,y+b*scale,oz+c*scale,ox+u*scale,y+v*scale,oz+w*scale,material,turn(owner,yaw)];
    });
  }

  // Same unsigned 32-bit mix and scattered position as TreeSite, range_forest.rs.
  const step=28;
  function mix(v) {
    v=Math.imul(v^(v>>>16),0x7feb352d);
    v=Math.imul(v^(v>>>15),0x846ca68b);
    return (v^(v>>>16))>>>0;
  }
  function site(i,j) {
    const seed=(Math.imul(i,73856093)^Math.imul(j,19349663))>>>0;
    return [i*step+mix(seed^0x2ccc6f21)%step,j*step+mix(seed^0x5d23d40b)%step,seed];
  }
  const growth=seed=>88+mix(seed^0x63d83595)%25;
  const treeGrowth=(x,z)=>growth(site(Math.floor(x/step),Math.floor(z/step))[2]);
  function* grove(points,radius,strength,width,depth) {
    const candidates=new Map(),square=radius*radius;
    for(let k=0;k<Math.max(1,points.length-1);k++) {
      let [a,b]=points[k],[c,d]=points[k+1]||points[k];
      if(b>d) [a,b,c,d]=[c,d,a,b];
      const dx=c-a,dz=d-b,length=dx*dx+dz*dz;
      const last=Math.floor(Math.min(depth-1,d+radius)/step);
      for(let j=Math.floor(Math.max(0,b-radius)/step);j<=last;j++) {
        let left=Math.min(a,c),right=Math.max(a,c);
        if(dz) {
          const lo=Math.max(0,j*step-radius-b),hi=Math.min(dz,(j+1)*step-1+radius-b);
          left=a+Math.floor(Math.min(lo*dx,hi*dx)/dz);
          right=a+Math.floor(Math.max(lo*dx,hi*dx)/dz);
        }
        const end=Math.floor(Math.min(width-1,right+radius)/step);
        for(let i=Math.floor(Math.max(0,left-radius)/step);i<=end;i++) {
          const [x,z,seed]=site(i,j);
          if(x>=width||z>=depth||mix(seed^0x413c5081)%100>=strength) continue;
          const px=x-a,pz=z-b,dot=px*dx+pz*dz;
          const dist=dot<=0?px*px+pz*pz:dot>=length?(x-c)**2+(z-d)**2:(px*dz-pz*dx)**2/length;
          if(dist<=square) candidates.set(j+","+i,[mix(seed^0x6acd384b),j,i,x,z,seed]);
        }
      }
    }
    if(!candidates.size) {
      const [x,z]=points[0];
      yield [x,z,site(Math.floor(x/step),Math.floor(z/step))[2]];
    }
    const sorted=Array.from(candidates.values()).sort((a,b)=>b[0]-a[0]||b[1]-a[1]||b[2]-a[2]);
    for(const [,,,x,z,seed] of sorted) yield [x,z,seed];
  }

  class Unsuitable extends Error {}
  class Occupied {
    constructor() {this.buckets=new Map();}
    *keys(l,t,r,b) {
      for(let j=Math.floor(t/64);j<=Math.floor((b-1)/64);j++)
        for(let i=Math.floor(l/64);i<=Math.floor((r-1)/64);i++) yield i+","+j;
    }
    blocked(l,t,r,b,gap,ignore) {
      for(const key of this.keys(l-gap,t-gap,r+gap,b+gap)) {
        const entries=this.buckets.get(key);
        if(!entries) continue;
        for(const [x,z,u,w,id] of entries)
          if(id!==ignore&&x<r+gap&&l-gap<u&&z<b+gap&&t-gap<w) return true;
      }
      return false;
    }
    add(rect) {
      for(const key of this.keys(...rect)) {
        if(!this.buckets.has(key)) this.buckets.set(key,[]);
        this.buckets.get(key).push(rect);
      }
    }
  }

  // The same support graph, integer volume test and thresholds as _stone_grade.
  function stoneGrade(ground,stride,left,top,rows,family,scale) {
    const links=rows.map((_,i)=>i);
    function root(i) {
      while(links[i]!==i) i=links[i];
      return i;
    }
    function overlap(a,b) {
      return a[0]<b[3]&&b[0]<a[3]&&a[2]<b[5]&&b[2]<a[5];
    }
    for(let i=0;i<rows.length;i++) for(let j=0;j<i;j++) {
      const a=rows[i],b=rows[j];
      if((a[1]===b[4]||b[1]===a[4])&&overlap(a,b)) links[root(i)]=root(j);
    }
    const stacks=new Map();
    rows.forEach((row,i)=>{
      const id=root(i);
      if(!stacks.has(id)) stacks.set(id,[]);
      stacks.get(id).push(row);
    });
    const buried="Здесь грунт закроет почти весь камень или насыпь. Сместите деталь или выровняйте площадку.";
    let total=0,visible=0,level=Infinity,highest=-Infinity,profile=0;
    for(const group of stacks.values()) {
      let y=Infinity,height=0;
      for(const [x,base,z,u,v,w] of group) {
        height=Math.max(height,v);
        if(base!==0) continue;
        for(let j=z;j<w;j++) for(let i=x,k=(j-top)*stride+x-left;i<u;i++,k++)
          y=Math.min(y,ground[k]);
      }
      if(y===Infinity) throw new Unsuitable("У камня нет опоры.");
      level=Math.min(level,y);highest=Math.max(highest,y);profile=Math.max(profile,height);
      let volume=0,open=0;
      for(const row of group) {
        row[1]+=y;row[4]+=y;
        const [x,base,z,u,v,w,mat]=row;
        const amount=(v-base)*(u-x)*(w-z);
        let exposed=0;
        for(let j=z;j<w;j++) for(let i=x,k=(j-top)*stride+x-left;i<u;i++,k++)
          exposed+=Math.max(0,v-Math.max(base,ground[k]));
        if(mat===17&&2*exposed<amount)
          throw new Unsuitable("Руду закроет склон. Сместите деталь или выровняйте площадку.");
        volume+=amount;open+=exposed;
      }
      const threshold=height<=4*scale?20:family==="bank"?34:40;
      if(100*open<threshold*volume) throw new Unsuitable(buried);
      total+=volume;visible+=open;
    }
    const dimension=Math.min(stride,ground.length/stride);
    if(100*visible<(family==="bank"?40:50)*total||highest-level>profile+Math.floor(dimension/3))
      throw new Unsuitable(buried);
    for(let i=0;i<rows.length;i++) for(let j=0;j<i;j++) {
      const a=rows[i],b=rows[j];
      if(overlap(a,b)&&a[1]<b[4]&&b[1]<a[4])
        throw new Unsuitable("При посадке камни пересекутся. Сместите деталь.");
    }
    for(const row of rows) {row[1]-=level;row[4]-=level;}
    return level;
  }

  function grade(sample,rect,rows,family,scale) {
    const [l,t,r,b]=rect,stride=r-l,ground=new Int32Array(stride*(b-t));
    for(let z=t,k=0;z<b;z++) for(let x=l;x<r;x++,k++) ground[k]=sample(x,z);
    if((family==="rock"||family==="bank")&&rows.every(r=>r[6]===6||r[6]===10||r[6]===17))
      return stoneGrade(ground,stride,l,t,rows,family,scale);
    let level=Infinity;
    const tolerance=["rock","tree","plant"].includes(family)?2*scale:1;
    let required=-Infinity;
    for(const [x,y,z,u,v,w,mat] of rows) {
      if(!mat) continue;
      let peak=-Infinity;
      for(let j=z;j<w;j++) for(let i=x,k=(j-t)*stride+x-l;i<u;i++,k++) {
        peak=Math.max(peak,ground[k]);
        if(y<=0) level=Math.min(level,ground[k]);
      }
      const limit=v<=0?0:y<=0?Math.min(tolerance,v-1):y;
      required=Math.max(required,peak-limit);
    }
    check(level!==Infinity,"У детали нет опоры.");
    if(required>level) throw new Unsuitable("Перепад высот под опорами. Сначала выровняйте площадку.");
    return level;
  }

  function prepare(state,project,commands) {
    const {cell,models,blockBudget,cols,rows:nz,origin:[ox,oz],size:[width,ceiling,depth]}=project;
    check(int(cell,2,64)&&int(blockBudget,0,Number.MAX_SAFE_INTEGER)&&
      (project.interpolated===undefined||typeof project.interpolated==="boolean")&&
      [state.base,state.materials,state.protected].every(v=>v?.length===nz*cols),
      "Неверные слои, шаг сетки или лимит блоков.");
    const land=host?.StudioWorldLand||(typeof module!=="undefined"&&module.exports&&require("./land.js"));
    check(land?.sampler,"Не подключён расчёт высоты рельефа.");
    const sample=land.sampler(state,project),occupied=new Occupied(),result=[];
    function put(asset,x,z,yaw,scale,index,growth=100,gap=0,probe=false,ignore) {
      let rows=stamp(asset,x,z,0,yaw,scale);
      if(growth!==100) {
        for(const row of rows) for(const k of [1,4]) row[k]=Math.floor((row[k]*growth+50)/100);
        if(rows.some(row=>row[1]>=row[4])) rows=stamp(asset,x,z,0,yaw,scale);
      }
      let l=Infinity,t=Infinity,r=-Infinity,b=-Infinity;
      for(const a of rows) {
        l=Math.min(l,a[0]);t=Math.min(t,a[2]);r=Math.max(r,a[3]);b=Math.max(b,a[5]);
      }
      if(l<ox||t<oz||r>ox+cols*cell||b>oz+nz*cell||r>width||b>depth)
        throw new Unsuitable("Габарит выходит за границы поля.");
      for(let j=Math.floor((t-oz)/cell);j<=Math.floor((b-oz-1)/cell);j++) {
        for(let i=Math.floor((l-ox)/cell);i<=Math.floor((r-ox-1)/cell);i++)
          if(state.protected[j*cols+i]) throw new Unsuitable("Здесь вода или защищённая территория.");
      }
      if(occupied.blocked(l,t,r,b,gap,ignore)) throw new Unsuitable("Место занято другой деталью.");
      const rect=[l,t,r,b],level=grade(sample,rect,rows,asset.family,scale);
      if(level<1||rows.some(a=>level+a[1]<0||level+a[4]>ceiling))
        throw new Unsuitable("Деталь выходит за границы высоты карты.");
      check(result.length+(ignore===undefined ? rows.length : 0)<=blockBudget,
            "Недостаточно свободных блоков. Уменьшите плотность или число объектов.");
      if(!probe) occupied.add([...rect,index]);
      for(const row of rows) {
        row[1]+=level;row[4]+=level;row.push(index);
        if(!probe) result.push(row);
      }
      return rows;
    }

    for(let index=0;index<commands.length;index++) {
      const cmd=commands[index],{kind,model,points,radius,strength}=cmd;
      if(kind!=="place"&&kind!=="forest") continue;
      try {
        check(typeof model==="string"&&Object.prototype.hasOwnProperty.call(models,model),"Неизвестная модель.");
        const asset=models[model];
        if(kind==="place") {
          check(int(cmd.x,0,width-1)&&int(cmd.z,0,depth-1)&&int(cmd.scale,1,3)&&int(cmd.yaw,0,3),
                "Проверьте координаты, размер и поворот.");
          put(asset,cmd.x,cmd.z,cmd.yaw,cmd.scale,index);
          continue;
        }
        check(asset.family==="tree","Для леса выберите дерево.");
        check(int(radius,1,2147483647)&&int(strength,1,100)&&Array.isArray(points)&&points.length&&
              points.every(p=>Array.isArray(p)&&p.length===2&&int(p[0],0,width-1)&&int(p[1],0,depth-1)),
              "Проверьте радиус, плотность и точки леса.");
        const gap=2+Math.floor((100-strength)*Math.max(asset.size[0],asset.size[2])/100);
        const start=result.length;
        let reason="";
        for(const [x,z,seed] of grove(points,radius,strength,width,depth)) {
          try {put(asset,x,z,seed%4,1,index,growth(seed),gap);}
          catch(error) {
            if(!(error instanceof Unsuitable)) throw error;
            reason=error.message;
          }
        }
        check(result.length>start,"Нет места для деревьев. "+reason);
      } catch(error) {throw new Error("Действие №"+(index+1)+". "+error.message);}
    }
    // The cursor uses the same spatial buckets, slope grading and budget as
    // the next click. A probe must never reserve space or consume a block.
    return {
      blocks:result,
      preview(cmd) {
        const model=models[cmd.model];
        if(!Object.hasOwn(models,cmd.model)||!model||cmd.kind!=="place")
          throw Error("Выберите элемент.");
        const old=commands[cmd.moving];
        const ignore=old?.kind==="place" && old.model===cmd.model && old.scale===cmd.scale &&
          Number.isInteger(cmd.moving) ? cmd.moving : undefined;
        return put(model,cmd.x,cmd.z,cmd.yaw,cmd.scale,-1,100,0,true,ignore);
      }
    };
  }

  function apply(state,project,commands) {
    return prepare(state,project,commands).blocks;
  }

  const api={apply,prepare,stamp,treeGrowth};
  if(host) host.StudioWorldSites=api;
  if(typeof module!=="undefined"&&module.exports) module.exports=api;
})(typeof window==="undefined"?null:window);

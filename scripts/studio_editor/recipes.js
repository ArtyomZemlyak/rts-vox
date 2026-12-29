/* Resolve a Studio v1 plan with the exact weighted draws used by studio_library.
 * An imported recipe is frozen to explicit editable instances. Zones, focus and
 * terrain stay attached to the edited plan. The source is never overwritten. */
"use strict";
function studioRecipes(data, layout, cryptoApi=globalThis.crypto) {
  const fail=message=>{throw new Error(message);};
  const valid=(v,min,max)=>Number.isInteger(v)&&v>=min&&v<=max;
  function manual(plan,name="own") {
    if(!plan || typeof plan!=="object" || Array.isArray(plan)) fail("Нужен план studio-plan/1");
    const L=layout(data,plan);
    const {seed,focus,reserved,scatter=[],...base}=plan;
    const list=base.placements;
    if(!Array.isArray(list)||!Array.isArray(scatter)||list.length+scatter.length>24)
      fail("Проверьте список объектов и участков расстановки");
    base.placements=[];
    for(const item of list) {
      if(!item || typeof item!=="object"||Array.isArray(item)) fail("Некорректный объект в плане");
      const {repeat=[1,1],...raw}=item;
      const shape=L.clean(raw), [u,w]=L.model(shape).step;
      if(!Array.isArray(repeat)||repeat.length!==2||!repeat.every(x=>valid(x,1,24))) fail("Проверьте число повторов");
      for(let j=0;j<repeat[1];j++) for(let i=0;i<repeat[0];i++) {
        if(base.placements.length>=24) fail("В плане более 24 объектов");
        base.placements.push({...shape,at:[shape.at[0]+i*u,shape.at[1]+j*w]});
      }
    }
    return {L,name,map:L.readTerrain(base.terrain),list:L.read(base)};
  }
  async function expand(plan,name="own") {
    const result=manual(plan,name);
    const {list,L,map}=result;
    const {scatter=[],seed=0}=plan;
    if(scatter.length&&!cryptoApi?.subtle) fail("Генератору нужен Web Crypto. Откройте файл локально или через localhost.");
    const encoder=new TextEncoder();
    for(const [ix,group] of scatter.entries()) {
      if(!L.hasKeys(group,["bounds","count","choices","surfaces"]) || !L.rect(group.bounds)
        || !valid(group.count,1,24-list.length) || !Array.isArray(group.choices)||!valid(group.choices.length,1,24))
        fail("Проверьте участок расстановки №"+(ix+1)+" и лимит 24 объектов");
      const {count,choices,bounds:[x,z,right,bottom],surfaces=Object.keys(L.surfaces)}=group;
      if(!Array.isArray(surfaces)||!surfaces.length||surfaces.some(s=>typeof s!=="string"||!Object.hasOwn(L.surfaces,s)))
        fail("Некорректные поверхности для расстановки");
      const allowed=new Set(surfaces);
      let total=0;
      const table=choices.map(item=>{
        if(!L.hasKeys(item,["id","weight","variant","scale","yaw"])||L.byId.get(item.id)?.type!=="object")
          fail("Расставлять группами можно только объекты окружения");
        const {weight=1,...object}=item;
        if(!valid(weight,1,1000)) fail("Вес варианта должен быть от 1 до 1000");
        total+=weight;
        return {end:total,locked:"yaw" in item,p:L.clean({...object,at:[0,0]})};
      });
      let accepted=0;
      for(let i=0;i<count*64 && accepted<count;i++) {
        const msg=encoder.encode(["studio",1,seed,ix,i].join("/"));
        const words=new DataView(await cryptoApi.subtle.digest("SHA-256",msg));
        const draw=(index,n)=>Number(words.getBigUint64(index*8,true)%BigInt(n));
        const a=draw(0,total), {p,locked}=table.find(e=>a<e.end);
        const q={...p,yaw:locked?p.yaw:draw(1,4)}, [w,,d]=L.model(q).size;
        if(w>right-x || d>bottom-z) continue;
        const u=x+draw(2,right-x-w+1), v=z+draw(3,bottom-z-d+1);
        q.at=[u,v];
        let ok=true;
        for(let j=Math.floor(v/L.cell);ok&&j*L.cell<v+d;j++)
          for(let k=Math.floor(u/L.cell);k*L.cell<u+w;k++)
            if(!allowed.has(map?.[j][k][1]??"grass")) {ok=false;break;}
        if(!ok) continue;
        const issue=L.check([...list,q],map);
        if(issue) {
          if(L.budget([...list,q]).blocks>L.limits.blocks) fail(issue);
          continue;
        }
        list.push(q);
        accepted++;
      }
      if(accepted<count) fail("Участок №"+(ix+1)+" вмещает "+accepted+" из "+count+". Уменьшите плотность или смените зерно.");
    }
    return result;
  }
  // A broad shoulder and an opposing apron flank a continuous traversal lane.
  // Terrain is quantized in metres so the same supported footprints also work
  // on small slices. No noise below the physical support grid.
  function landscape(type,seed,side,count) {
    if(!["grove","quarry","spur","empty"].includes(type)||!valid(seed,0,4294967295)
        || ![512,1024,2048].includes(side)||!valid(count,1,24)) fail("Проверьте параметры генератора");
    const cell=side===2048?64:32,n=side/cell;
    const phi=(seed%991)*2*Math.PI/991, twist=((seed>>>6)%617)*2*Math.PI/617;
    const cells=Array.from({length:n},(_,j)=>Array.from({length:n},(_,i)=>{
      const x=(i+.5)/n,z=(j+.5)/n;
      if(type==="empty") return [80,"grass"];
      const rim=.48+.065*Math.sin(z*7+phi)+.028*Math.sin(z*14+twist);
      const ledge=Math.max(0,Math.floor((rim-.08-x)*10));
      const swale=x-.78-.058*Math.cos(z*6+phi);
      if(type==="quarry") {
        const r=Math.hypot((x-.64)*1.05,(z-.47)*.88)+.039*Math.sin(z*11+phi);
        const h=Math.min(4,Math.max(0,Math.floor((r-.16)*11)));
        const level=i>n/2+1&&Math.abs(z-.5)<.078?0:h;
        return [60+level*14,level===0?"sand":h===2&&x<.44&&z<.5?"ore":"rock"];
      }
      if(i===n/2-1||i===n/2) return [80,type==="spur"?"rock":"natural"];
      if(ledge) return [80+ledge*(type==="spur"?22:8),type==="spur"||ledge>1?"rock":"grass"];
      return Math.abs(swale)<.073 ? [78,"sand"] : [80,"grass"];
    }));
    const plan={schema:"studio-plan/1",version:1,seed,terrain:{cell,cells},placements:[]};
    if(type==="empty") return plan;
    const pine=[{id:"pine",weight:3},{id:"pine",variant:"young",weight:2},
      {id:"pine",variant:"fir",scale:2,weight:2},{id:"windfall",variant:"snag"}];
    const rocks=[{id:"crag",variant:"weathered",weight:2},{id:"erratic",weight:2},
      {id:"erratic",variant:"flat",weight:2},{id:"erratic",variant:"split"}];
    const bounds=[32,32,side-32,side-32];
    plan.reserved=type==="quarry"?[[side/2,side/2-cell,side,side/2+cell]]:
      [[side/2-cell,0,side/2+cell,side]];
    const trees=type==="quarry"?0:Math.round(count*(type==="spur"?.29:.75));
    plan.scatter=[];
    if(count>trees) plan.scatter.push({bounds,count:count-trees,
      surfaces:type==="quarry"?["rock","ore","sand"]:["rock","grass","sand"],
      choices:type==="quarry"?[...rocks,{id:"crag",variant:"ore",weight:3}]:rocks});
    if(trees) plan.scatter.push({bounds,count:trees,choices:pine,surfaces:["grass"]});
    return plan;
  }
  return {manual,expand,landscape};
}
if(typeof module!=="undefined") module.exports=studioRecipes;

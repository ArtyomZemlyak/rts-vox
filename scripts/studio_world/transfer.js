/* Translate Studio's resolved workshop instances. The world solver still owns
 * all support, reservation, water, ordering and collision decisions. */
(function(host) {
  "use strict";
  const node=typeof module==="object" && module.exports;
  const layout=node ? require("../studio_editor/layout.js") : studioLayout;
  const recipes=node ? require("../studio_editor/recipes.js") : studioRecipes;
  const sites=node ? require("./sites.js") : host.StudioWorldSites;

  async function read(project,raw,cryptoApi) {
    let plan;
    try { plan=JSON.parse(raw.replace(/^\uFEFF/,"")); }
    catch { throw Error("Не удалось прочитать JSON мастерской."); }
    if(plan?.schema!=="studio-plan/1")
      throw Error("Нужен studio-plan.json из мастерской. Для плана карты используйте Ctrl + O.");
    const {L,list,map}=await recipes({items:project.workshop},layout,cryptoApi).expand(plan);
    const objects=[], omitted=[];
    list.forEach((entry,i)=>{
      const {id,variant,scale,yaw,at}=entry;
      const card=L.byId.get(id);
      if(card.type!=="object") {
        omitted.push(card.title);
        return;
      }
      const model="studio_"+id+(variant==="default"?"":"_"+variant);
      const asset=project.models[model], shape=L.model(entry);
      const size=asset?.size;
      if(!size || asset.items.length!==shape.blockCount ||
          shape.size.some((n,k)=>n!==scale*size[yaw%2 ? 2-k : k]))
        throw Error("Проверьте версию каталога для модели «"+card.title+"».");
      objects.push({model,scale,yaw,at,size:shape.size,y:L.ground(map,...at),
                    label:(i+1)+". "+asset.name+" · ×"+scale+" · "+yaw*90+"°"});
    });
    if(!objects.length) throw Error("В плане нет предметов окружения для переноса.");
    return {objects,omitted};
  }

  function prepare(project,source,at,choice=-1,objectsOnly=false) {
    if(source.omitted.length && !objectsOnly)
      throw Error("В плане есть техника или игровые здания. Подтвердите их пропуск.");
    const items=choice===-1 ? source.objects : [source.objects[choice]];
    if(!items[0]) throw Error("Выберите предмет из списка.");
    const dx=at[0]-Math.min(...items.map(o=>o.at[0]));
    const dz=at[1]-Math.min(...items.map(o=>o.at[1]));
    let r=at[0], b=at[1], low=Infinity, high=-Infinity;
    const commands=items.map(({model,scale,yaw,at:[x,z],size:[w,h,d],y})=>{
      r=Math.max(r,x+dx+w); b=Math.max(b,z+dz+d);
      low=Math.min(low,y); high=Math.max(high,y+h);
      return {kind:"place",model,x:x+dx+Math.floor(w/2),z:z+dz+Math.floor(d/2),scale,yaw};
    });
    if(at[0]<0 || at[1]<0 || r>project.size[0] || b>project.size[2])
      throw Error("Группа выходит за край карты. Сместите её ближе к центру.");
    const group={commands,check};
    // Called on the resolved candidate, before drawing or mutating history.
    function check(state) {
      let dy;
      const expected=[];
      for(const [i,item] of items.entries()) {
        const [w,,d]=item.size, l=item.at[0]+dx, t=item.at[1]+dz;
        const y=state.heightAt(l,t);
        if(y==null) throw Error("Нет опоры под предметом "+item.label+".");
        if(i===0) dy=y-item.y;
        if(y!==item.y+dy)
          throw Error("Меняется перепад высот между предметами. Перенесите их по одному.");
        for(let z=t;z<t+d;z++) for(let x=l;x<l+w;x++)
          if(state.heightAt(x,z)!==y)
            throw Error("Выровняйте площадку под всем предметом, включая проёмы. "+item.label);
        const cmd=commands[i];
        expected.push(...sites.stamp(project.models[cmd.model],cmd.x,cmd.z,y,cmd.yaw,cmd.scale));
      }
      const rows=state.blocks.slice(-expected.length);
      if(rows.length!==expected.length || expected.some((box,i)=>box.some((n,k)=>n!==rows[i][k])))
        throw Error("Изменились блоки или привязка материалов. Проверьте площадку и каталог.");
      group.focus=[(at[0]+r)/2,(low+high)/2+dy,(at[1]+b)/2,Math.hypot(r-at[0],b-at[1],high-low)];
    }
    return group;
  }

  if(node) module.exports={read,prepare};
  else host.StudioTransfer={read,prepare};
})(typeof window==="object"?window:null);
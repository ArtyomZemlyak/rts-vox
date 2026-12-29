/* UI state contains only a validated list, a selection, and an optional
 * uncommitted placement. Camera and history are local to this document. */
"use strict";
(() => {
const $ = id => document.getElementById(id);
const data = JSON.parse($("bundle").textContent);
const recipes=studioRecipes(data,studioLayout);
let L = studioLayout(data), viewport = studioViewport(L, data);
const family = {all:"Все",nature:"Природа",shore:"Берег",industry:"Промзона",base:"База",
  modules:"Модули",rail:"Ж/д",units:"Техника"};
const types = {object:"Окружение",building:"Здание",unit:"Юнит",stock:"Foundry"};
const variants = {default:"Базовый",ore:"Руда",weathered:"Выветривание",split:"Раскол",flat:"Плита",
  fir:"Пихта",young:"Молодая",snag:"Сухостой",shingle:"Галька",basalt:"Базальт",fender:"Кранцы",
  twin:"Двойной",loaded:"Под нагрузкой",elbow:"Колено",stack:"Штабель",sealed:"Герметичный",
  array:"Антенный блок",slit:"Бойницы",glass:"Стекло",closed:"Закрытые",beacon:"Маяк",
  open:"Открытый",shelter:"Укрытие",cargo:"Грузовой",double:"Парный",reinforced:"Усиленный",
  empty:"Пустой",uplink:"Терминал",shield:"Щит",energy:"Энергия",kinetic:"Кинетика",mast:"Мачта"};
const materials={wood:"Древесина",foliage:"Крона",glass:"Стекло",steel:"Сталь",concrete:"Бетон",
  rock:"Скала",ore:"Феррит",sand:"Песок",soil:"Грунт",Plate:"Броня",Gun:"Орудие",Optic:"Оптика",
  Rubber:"Резина",Core:"Ядро",Steel:"Металл",Energy:"Энергия",Ivory:"Эмаль"};
const canvas=$("picture"), overlay=$("overlay"), port=$("viewport");
const metres = n => (n/10).toLocaleString("ru-RU",{maximumFractionDigits:1});
const ext = ([x,,z]) => metres(x)+" × "+metres(z)+" м";
const active = (btn,value) => btn.setAttribute("aria-pressed", String(value));
const inside = (p,max) => Number.isInteger(p) && p>=0 && p<max;
const clamp = (v,a,b) => Math.min(b,Math.max(a,v));
const el = (tag, cls, text) => {
  const result=document.createElement(tag);
  if(cls) result.className=cls;
  if(text!=null) result.textContent=text;
  return result;
};
function button(text,fn,icon,cls) {
  const b=el("button",cls);
  if(icon) {
    const svg=document.createElementNS("http://www.w3.org/2000/svg","svg");
    const use=document.createElementNS(svg.namespaceURI,"use");
    use.setAttribute("href","#"+icon);
    svg.append(use); b.append(svg);
  }
  if(text) b.append(document.createTextNode(text));
  b.onclick=fn;
  return b;
}
let state={list:[],selected:-1,map:null}, scene, view, hit, mode="harbor", pristine="";
let pending=null, gesture=null, guide=null, top=false, hand=false, grid=true;
let alternate=false, filter="all", nextPlan=null, drawing=0, timer, resized=false;
let painting=false, radius=0, cursor=null, volumes=false;
const past=[], future=[];
const chosen=()=>pending || state.list[state.selected];
const remaining=()=>state.list.filter((_,i)=>pending || i!==state.selected);
const dirty=()=>pristine!==L.write(state.list,state.map);
function notice(detail,bad=false) {
  clearTimeout(timer);
  const label=$("notice");
  label.textContent=detail; label.classList.toggle("warning",bad); label.hidden=!detail;
  if(detail) timer=setTimeout(()=>label.hidden=true, bad?4200:2300);
}
function capture(list,selected,replace=false,map=state.map) {
  const reason=L.check(list,map);
  if(reason) { notice(reason,true); return false; }
  if(!replace && L.write(list,map)!==L.write(state.list,state.map)) {
    past.push(state);
    if(past.length>80) past.shift();
    future.length=0;
  }
  state={list,selected:painting?-1:selected,map};pending=null;guide=null;gesture=null;alternate=false;
  scene=viewport.bake(state.list,false,map,!volumes);
  refresh();
  return true;
}
function travel(from,to) {
  if(!from.length) return;
  const next=from.pop();
  to.push(state);
  capture(next.list,next.selected,true,next.map);
}
function replacePlan({list,name,map=null,L:layout}) {
  L=layout;
  viewport=studioViewport(L,data); hit=null;
  $("pitch").textContent="Кисть · шаг "+metres(L.cell)+" м";
  $("project").title=metres(L.side)+" × "+metres(L.side)+" м";
  past.length=future.length=0;mode=name;$("project").value=name;
  pristine=L.write(list,map);hand=false;painting=false;cursor=null;
  capture(list,list.length?0:-1,true,map);
  fit();
  notice("");
}
function requestPlan(next) {
  if(!dirty()) { replacePlan(next); return; }
  nextPlan=next;
  $("project").value=mode;
  $("replace").showModal();
}
function example(name) {
  if(name==="empty") return {list:[],name,L:studioLayout(data)};
  return recipes.manual(data.scenes[name],name);
}
function select(index) {
  painting=false;cursor=null;
  state={...state,selected:index}; pending=guide=gesture=null;alternate=false;hand=false;
  refresh();notice("");
}
function prepare(id) {
  painting=false;cursor=null;
  state={...state,selected:-1};
  pending=L.initial(id); guide=gesture=null;
  hand=false;alternate=false;
  refresh();notice("");
}
function append(p) {
  if(!capture([...state.list,p],state.list.length)) return;
  expose(p); notice("Модель добавлена");
}
function autoAdd() {
  const p=chosen(); if(!p) return;
  const near=pending?[view.focus[0],view.focus[2]]:L.center(p);
  const q=L.fit(state.list,p,near,5,state.map);
  if(q) append(q);
  else notice(L.check([...state.list,L.place(p,[L.side/2,L.side/2])],state.map) || "Свободного места нет",true);
}
function modify(p) {
  if(pending) { pending=p; guide=null; inspector(); refreshHint(); drawGuide(); return; }
  if(state.selected<0) return;
  const updated=state.list.slice();updated[state.selected]=p;
  if(capture(updated,state.selected)) expose(p);
  else inspector();
}
function replaceVariant(update) {
  const prev=chosen(); if(!prev) return;
  const p={...prev,...update};
  if(pending){ modify(p); return; }
  const here=L.place(p,L.center(prev));
  // Keep the original anchor when a centre-preserving turn would collide.
  modify(L.check([...remaining(),here],state.map) ? p : here);
}
function rotate(dir=1) {
  const p=chosen(); if(p) replaceVariant({yaw:(p.yaw+dir+4)%4});
}
function remove() {
  if(pending){ select(-1); return; }
  if(state.selected>=0) capture(remaining(),-1);
}
function navButtons() {
  active($("stack"),alternate);active($("properties"),!alternate);
  $("selection").hidden=alternate||painting; $("sceneList").hidden=!alternate||painting;
  $("groundPanel").hidden=!painting;
  if(painting) active($("properties"),false);
}
function refreshHint() {
  const p=chosen();
  $("hint").textContent=painting ? "Тяните кисть по сетке · Esc завершить" : pending ? "Выберите место · R поворот · Esc отмена"
    : hand ? "Перетаскивайте для сдвига камеры"
    : p ? "Тяните модель для переноса · R поворот · D копия"
    : top ? "Выберите объект · Колесо меняет масштаб"
    : "Перетаскивайте для поворота · Щёлкните по модели";
  $("position").textContent=p && !pending ? "X "+metres(p.at[0])+"   Z "+metres(p.at[1])+" м" : "";
  overlay.dataset.mode=pending||painting?"drop":"";
  active($("space"),!top);active($("plan"),top&&!painting);active($("land"),painting);
  active($("volumes"),volumes);
  $("volumes").title=volumes?"Вернуть обычный вид":"Показать физические блоки на сцене";
  active($("pick"),!hand);active($("pan"),hand);active($("mesh"),grid);
}
function updateCards() {
  for(const card of $("items").children) if(card.dataset.id)
    active(card,card.dataset.id===chosen()?.id);
}
function refresh() {
  $("undo").disabled=!past.length; $("redo").disabled=!future.length;
  $("dirty").hidden=!dirty();$("export").disabled=state.list.length===0&&!state.map;
  const b=L.budget(state.list), area=$("usage");
  area.replaceChildren();
  for(const [key,title] of [["count","На участке"],["blocks","Детали окружения"],["bodies","Сборные корпуса"]]) {
    const r=el("div","row"),bar=el("progress");
    r.append(el("span","",title),el("span","",b[key]+" / "+L.limits[key]));
    bar.max=L.limits[key];bar.value=b[key];bar.setAttribute("aria-label",title);
    area.append(r,bar);
  }
  const stack=$("sceneList");stack.replaceChildren();
  state.list.forEach((p,i)=>{
    const b=button("",()=>{select(i);expose(p);});
    b.append(el("b","",String(i+1).padStart(2,"0")),el("span","",L.byId.get(p.id).title));
    active(b,state.selected===i);stack.append(b);
  });
  if(!state.list.length) stack.append(el("p","blank","Участок пуст. Выберите модель в библиотеке."));
  navButtons();inspector();updateCards();refreshHint();repaint();
}
function inspector() {
  const pane=$("selection"), p=chosen();
  pane.replaceChildren();
  if(!p) {
    const side=L.hi-L.lo;
    pane.append(el("p","type","Рабочая зона"),el("h2","",ext([side,0,side])),
      el("p","desc","Выберите объект на сцене или добавьте модель из библиотеки."),
      button("Показать состав",()=>{alternate=true;navButtons();},"layers","action"));
    return;
  }
  const card=L.byId.get(p.id), shape=L.model(p);
  pane.append(el("div","type",types[card.type]+" · "+family[card.family]),el("h2","",card.title));
  const preview=el("canvas","model");preview.width=480;preview.height=230;
  const draw=viewport.thumbnail(preview,p,!volumes);
  const shown={
    body:card.type==="stock"?"3D-корпус Foundry":"авторский 3D-корпус",
    surface:"внешние поверхности", mixed:"внешние поверхности и физические блоки",
    physics:"физические блоки",
    blocks:card.type==="object"?"физические блоки":
      "физические блоки. Для этого варианта и масштаба корпус не встроен"
  }[draw];
  preview.title=[card.title,variants[p.variant]||p.variant,"×"+p.scale,p.yaw*90+"°",shown].join(" · ");
  preview.setAttribute("role","img");preview.setAttribute("aria-label",preview.title);
  pane.append(preview);
  const swatches=el("div","strip");
  for(const m of new Set(shape.boxes.map(box=>box[6]))) {
    const swatch=el("span");swatch.title="Материал блока — "+(materials[m]||m);swatch.style.backgroundColor=data.palette[m];
    swatch.setAttribute("aria-label",swatch.title);swatches.append(swatch);
  }
  pane.append(el("div","dim",ext(shape.size)+" · Высота "+metres(shape.size[1])+" м"),swatches);
  pane.append(el("p","desc",(pending?"После установки":"На сцене")+" — "+shown+"."));
  if(card.description) pane.append(el("p","desc",card.description));
  if(shape.step[0]!==shape.size[0] || shape.step[1]!==shape.size[2])
    pane.append(el("p","desc","Шаг стыковки "+ext([shape.step[0],0,shape.step[1]])));
  if(card.variants.length>1) {
    const label=el("label","variant","Исполнение"), v=el("select");
    for(const k of card.variants) v.add(new Option(variants[k]||k,k));
    v.value=p.variant;v.onchange=()=>replaceVariant({variant:v.value});
    label.append(v);pane.append(label);
  }
  if(card.scales.length>1) {
    const scale=el("div","quick");
    for(const step of card.scales) {
      const b=button("×"+step,()=>replaceVariant({scale:step}));
      active(b,p.scale===step);b.title="Масштаб ×"+step;scale.append(b);
    }
    pane.append(scale);
  }
  if(card.type!=="object") {
    const teams=el("div","quick");
    for(const ally of [true,false]) {
      const b=button(ally?"Союзник":"Противник",()=>modify({...p,allied:ally}));
      active(b,(p.allied??true)===ally);teams.append(b);
    }
    pane.append(teams);
  }
  if(!pending) {
    const coords=el("div","coords");
    ["X, м","Z, м"].forEach((label,i)=>{
      const a=el("label","",label), input=el("input");
      input.type="number";input.min=String(L.lo/10);input.max=String((L.hi-shape.size[2*i])/10);
      input.step=".1";input.value=String(p.at[i]/10);
      input.onchange=()=>{
        if(!input.checkValidity() || !Number.isFinite(input.valueAsNumber)) {
          input.value=String(p.at[i]/10);notice("Укажите точные координаты в пределах площадки",true);
          return;
        }
        const at=p.at.slice();at[i]=Math.round(input.valueAsNumber*10);modify({...p,at});
      };
      input.onkeydown=e=>{if(e.key==="Enter")input.blur();};
      a.append(input); coords.append(a);
    });
    pane.append(coords);
  }
  const spin=el("div","quick"), ccw=button("−90°",()=>rotate(-1),"rotate"),cw=button("+90°",()=>rotate(),"rotate");
  ccw.querySelector("svg").classList.add("flip");
  spin.append(ccw,el("span","number",p.yaw*90+"°"),cw); pane.append(spin);
  const action=el("div","action quick");
  if(pending) {
    const add=button("Добавить",autoAdd,"plus","primary");add.title="Найти свободное место рядом с центром вида";
    action.append(add,button("Отмена",()=>select(-1)));
  } else {
    const del=button("",remove,"trash","remove");
    del.title="Удалить";del.setAttribute("aria-label","Удалить");
    action.append(button("Создать копию",autoAdd,"copy"),del);
  }
  pane.append(action);
}
const cardsById=new Map();
function catalog() {
  const controls=$("filters");controls.replaceChildren();
  for(const [key,label] of Object.entries(family)) {
    const b=button(({industry:"Завод",units:"Юниты"})[key]||label,()=>{filter=key;catalog();});
    b.title=label;
    active(b,key===filter);controls.append(b);
  }
  const search=$("searchBox").value.trim().toLocaleLowerCase("ru").split(/\s+/);
  const cards=$("items");
  const matches=data.items.filter(card=>{
    const all=[card.id,card.title,card.description,family[card.family],...card.tags].join(" ").toLocaleLowerCase("ru");
    return (filter==="all"||filter===card.family)&&search.every(k=>all.includes(k));
  });
  cards.replaceChildren();cards.scrollTop=0;
  $("total").textContent=matches.length;
  if(!matches.length) cards.append(el("p","blank","Нет совпадений. Попробуйте другой раздел или запрос."));
  for(const entry of matches) {
    if(cardsById.has(entry.id)) {cards.append(cardsById.get(entry.id));continue;}
    const p=L.initial(entry.id);
    const b=button("",()=>prepare(entry.id),null,"card");
    const thumb=el("canvas");thumb.width=252;thumb.height=170;
    const full=entry.kind && data.resources.find(e=>e.family==="foundry"&&e.id===entry.kind);
    if(!full?.preview) viewport.thumbnail(thumb,p);
    b.dataset.id=entry.id;b.title=full?.preview?"Снимок из каталога Foundry. Текущий вид — в свойствах модели.":entry.description;
    b.append(full?.preview?cover(full,"tile"):thumb,el("span","",entry.title),el("small","",ext(L.model(p).size)),el("i","","+"));
    cardsById.set(entry.id,b);
    cards.append(b);
  }
  updateCards();
}

function repaint() {
  if(!drawing) drawing=requestAnimationFrame(paint);
}
function fit() {
  view=viewport.fitView(painting?[0,L.side,0,L.side,0]:scene.extent,Math.max(1,port.clientWidth),Math.max(1,port.clientHeight),top);
  repaint();
}
function expose(p) {
  if(!hit) return;
  const [x,z]=L.center(p), h=L.model(p).size[1]/2+L.ground(scene.map,...p.at)-scene.base;
  const [i,j]=hit.cam.project(x,h,z);
  if(i<hit.w*.05 || j<hit.h*.05 || i>hit.w*.95 || j>hit.h*.95)
    view.focus=[x,top?0:h,z];
}
function paint() {
  drawing=0;
  const w=port.clientWidth,h=port.clientHeight;
  if(!w || !h) return;
  const live=gesture && ["orbit","pan"].includes(gesture.kind);
  const ratio=Math.min(window.devicePixelRatio*(live?1:1.32),Math.sqrt((live?240000:1150000)/(w*h)));
  const width=Math.max(1,Math.round(ratio*w)), height=Math.max(1,Math.round(ratio*h));
  if(canvas.width!==width || canvas.height!==height) {
    canvas.width=overlay.width=width;
    canvas.height=overlay.height=height;
  }
  const step=Number($("snap").value);
  hit=viewport.render(canvas,scene,view,{active:state.selected,grid:grid?step:0});
  const unit=hit.cam.k*w/width;
  const stepLen=[1,2,5,10,20,50,100,200].find(k=>k*unit>=54) || 200;
  $("ruler").querySelector("i").style.width=(stepLen*unit)+"px";
  $("ruler").querySelector("span").textContent=metres(stepLen)+" м";
  const north=port.querySelector(".north");
  north.style.transform="rotate("+view.az+"rad)";
  north.querySelector("b").style.transform="rotate("+(-view.az)+"rad)";
  drawGuide();
}
function drawGuide() {
  if(!hit) return;
  const ctx=overlay.getContext("2d"), cam=hit.cam;
  ctx.clearRect(0,0,overlay.width,overlay.height);
  if(painting) {
    ctx.strokeStyle="#bccfd758";ctx.lineWidth=1;
    for(let i=0;i<L.n;i++) for(let j=0;j<L.n;j++) {
      viewport.outline(ctx,cam,i*L.cell,j*L.cell,L.cell,L.cell);ctx.stroke();
    }
    drawBrush(ctx,cam);return;
  }
  const p=guide?.p || (!pending && chosen());
  if(!p) return;
  const [x,z]=p.at,[w,h,d]=L.model(p).size;
  ctx.lineWidth=2*hit.w/port.clientWidth;
  ctx.strokeStyle=guide?.error?"#ff9474":"#85f4db";
  ctx.fillStyle=guide?.error?"#e9775030":"#8ef9dc1d";
  const level=(x>=0 && z>=0 && x<L.side && z<L.side) ? L.ground(scene.map,x,z)-scene.base : 0;
  viewport.outline(ctx,cam,x,z,w,d,level);
  if(guide) ctx.fill();
  ctx.stroke();
  if(!guide || top) return;
  ctx.lineWidth*=.65;
  ctx.setLineDash([6,4]);
  const points = [[x,z],[x+w,z],[x+w,z+d],[x,z+d]];
  const upper=points.map(([a,b])=>cam.project(a,h+level,b));
  ctx.beginPath();
  upper.forEach(([i,j],n)=>n?ctx.lineTo(i,j):ctx.moveTo(i,j));ctx.closePath();
  points.forEach(([a,b],n)=>{
    const [i,j]=cam.project(a,level,b);ctx.moveTo(i,j);ctx.lineTo(upper[n][0],upper[n][1]);
  });
  ctx.stroke();ctx.setLineDash([]);
}
function local(e) {
  const r=port.getBoundingClientRect(),i=(e.clientX-r.left)*hit.w/r.width,j=(e.clientY-r.top)*hit.h/r.height;
  return {i,j,ground:viewport.terrainPoint(scene,hit.cam,i,j),owner:i>=0&&j>=0&&i<hit.w&&j<hit.h?
    hit.owners[Math.floor(j)*hit.w+Math.floor(i)]:-1};
}
function ghost(p) {
  const others=remaining();
  guide={p,error:L.check([...others,p],state.map)};
  $("position").textContent="X "+metres(p.at[0])+"   Z "+metres(p.at[1])+" м";
  $("hint").textContent=guide.error || (pending?"Нажмите для установки · R поворот":"Отпустите для установки");
  drawGuide();
}
function coord([x,z]) {
  const i=Math.floor(x/L.cell), j=Math.floor(z/L.cell);
  return inside(i,L.n)&&inside(j,L.n) ? [i,j] : null;
}
function showTile(pos) {
  cursor=pos;
  if(!pos) { $("sample").textContent=""; return; }
  const [i,j]=pos;
  const [y,s]=state.map?.[j]?.[i] || [80,"grass"];
  $("sample").textContent=L.surfaces[s][0]+" · "+metres(y)+" м";
  $("position").textContent="X "+(i+1)+"   Z "+(j+1);
}
function drawBrush(ctx,cam) {
  const cells=gesture?.tiles || (cursor && L.affected(cursor,cursor,radius));
  if(!cells) return;
  ctx.fillStyle="#7df1d43e";ctx.lineWidth=1.5;ctx.strokeStyle="#96ffee";
  for(const cell of cells) {
    const i=cell%L.n, j=Math.floor(cell/L.n);
    viewport.outline(ctx,cam,i*L.cell,j*L.cell,L.cell,L.cell);
    ctx.stroke();ctx.fill();
  }
}
function stroke(g,pos) {
  showTile(pos);
  if(pos) {
    for(const tile of L.affected(g.last||pos,pos,radius)) g.tiles.add(tile);
    g.last=pos;
  } else g.last=null;
  drawGuide();
}
function finishStroke(g) {
  const set=$("heightSwitch").checked, input=$("setHeight");
  if(set && (!input.checkValidity() || !Number.isFinite(input.valueAsNumber))) {
    notice("Высота должна быть от 0,1 до 38,3 м",true);
    return;
  }
  const material=$("surface").value||null;
  if(!material && !set) {notice("Выберите покрытие или высоту",true);return;}
  const map=L.brush(state.map,g.tiles,material,set?Math.round(input.valueAsNumber*10):null);
  if(capture(state.list,-1,false,map)) showTile(cursor);
}
for(const [key,[title]] of Object.entries(L.surfaces))
  $("surface").add(new Option(title,key));
$("surface").value="rock";
$("heightSwitch").onchange=()=>{$("setHeight").disabled=!$("heightSwitch").checked;};
for(let r=0;r<=2;r++) {
  const size=1+2*r;
  const b=button(size+" × "+size,()=>{
    radius=r;
    for(const node of $("diameter").children) active(node,node===b);
    drawGuide();
  });
  b.title="Размер кисти";active(b,!r);$("diameter").append(b);
}
function brushMode() {
  if(painting) {projection(true);return;}
  select(-1);painting=true;top=true;hand=false;
  view=viewport.fitView([0,L.side,0,L.side,0],port.clientWidth,port.clientHeight,true);
  showTile(null);refreshHint();navButtons();repaint();
}
$("land").onclick=brushMode;
$("landDone").onclick=()=>projection(false);

function cancelDrag() {
  gesture=null;guide=null;refreshHint();repaint();
}
overlay.onpointerdown=e=>{
  if(!hit || gesture || e.button>1) return;
  overlay.setPointerCapture(e.pointerId);
  const {ground,owner}=local(e);
  const kind=e.button===1||hand||e.shiftKey?"pan":painting?"brush":pending?"drop":owner>=0?"move":top?"pan":"orbit";
  if(kind==="move" && owner!==state.selected) select(owner);
  gesture={kind,x:e.clientX,y:e.clientY,owner,start:ground,view,cam:hit.cam,drag:false,id:e.pointerId};
  if(kind==="brush") {
    gesture.tiles=new Set();stroke(gesture,coord(ground));return;
  }
  overlay.dataset.mode=kind==="move"?"move":kind==="drop"?"drop":"hold";
};
overlay.onpointermove=e=>{
  if(!hit) return;
  const {ground,owner}=local(e), step=e.altKey?1:Number($("snap").value);
  if(!gesture) {
    if(painting) {showTile(coord(ground));drawGuide();return;}
    if(pending && !hand) ghost(L.place(pending,ground,step));
    overlay.dataset.mode=pending?"drop":!hand&&owner>=0?"choose":"";
    return;
  }
  const g=gesture;
  if(e.pointerId!==g.id) return;
  if(g.kind==="brush"){stroke(g,coord(ground));return;}
  const dx=e.clientX-g.x,dy=e.clientY-g.y;
  if(!g.drag && dx*dx+dy*dy<9) return;
  g.drag=true;
  if(g.kind==="move") {
    const p=chosen();
    ghost({...p,at:p.at.map((a,i)=>a+Math.round((ground[i]-g.start[i])/step)*step)});
  } else if(g.kind==="drop") ghost(L.place(pending,ground,step));
  else if(g.kind==="pan") {
    const scale=512/g.view.zoom/Math.min(port.clientWidth,port.clientHeight);
    const a=-dx*scale, b=-dy*scale/Math.sin(g.view.el);
    const s=Math.sin(g.view.az),c=Math.cos(g.view.az);
    let [x,y,z]=g.view.focus;
    view={...g.view,focus:[clamp(x+a*c+b*s,-128,640),y,clamp(z-a*s+b*c,-128,640)]};
    repaint();
  } else {
    view={...g.view,az:g.view.az+dx*.008,el:clamp(g.view.el+dy*.006,.17,1.49)};
    repaint();
  }
};
overlay.onpointerup=e=>{
  const g=gesture;
  if(!g || g.id!==e.pointerId) return;
  gesture=null;
  if(g.kind==="brush") finishStroke(g);
  else if(g.kind==="drop") {
    const p=L.place(pending,local(e).ground,e.altKey?1:Number($("snap").value));
    append(p);
  } else if(g.kind==="move" && g.drag && guide) {
    if(!guide.error) modify(guide.p); else notice(guide.error,true);
  } else if(!g.drag && g.owner<0 && !hand && !pending) select(-1);
  cancelDrag();
};
overlay.onpointercancel=cancelDrag;
overlay.onlostpointercapture=()=>{if(gesture)cancelDrag();};
overlay.onpointerleave=()=>{if(!gesture && painting){showTile(null);drawGuide();}if(!gesture && guide) {guide=null;drawGuide();refreshHint();}};
function zoom(factor,anchor) {
  if(!hit || gesture) return;
  const next=clamp(view.zoom*factor,.045,80);
  if(anchor) {
    const t=1-view.zoom/next, [x,y,z]=view.focus;
    view.focus=[x+(anchor[0]-x)*t,y*(1-t),z+(anchor[1]-z)*t];
  }
  view.zoom=next;
  guide=null;repaint();
}
overlay.addEventListener("wheel",e=>{
  e.preventDefault();
  if(hit) zoom(Math.exp(clamp(-e.deltaY*.0018,-.48,.48)),local(e).ground);
},{passive:false});
function projection(value) {
  if(value===top&&!painting) return;
  painting=false;cursor=null;navButtons();
  top=value;guide=null;fit();refreshHint();
}
$("plusButton").onclick=()=>zoom(1.27);
$("minusButton").onclick=()=>zoom(1/1.27);
$("fitButton").onclick=fit;
$("space").onclick=()=>projection(false);
$("plan").onclick=()=>projection(true);
$("pick").onclick=()=>{hand=false;refreshHint();};
$("pan").onclick=()=>{if(painting)projection(true);hand=true;guide=null;drawGuide();refreshHint();};
$("volumes").onclick=()=>{
  volumes=!volumes;scene=viewport.bake(state.list,false,state.map,!volumes);
  inspector();refreshHint();notice(volumes?"Показаны физические блоки":"Восстановлен обычный вид");
  repaint();
};
$("mesh").onclick=()=>{grid=!grid;refreshHint();repaint();};
$("snap").onchange=()=>{grid=true;guide=null;refreshHint();repaint();};
$("undo").onclick=()=>travel(past,future);
$("redo").onclick=()=>travel(future,past);
$("stack").onclick=()=>{if(painting)projection(true);alternate=true;navButtons();};
$("properties").onclick=()=>{if(painting)projection(true);alternate=false;navButtons();};
$("searchBox").oninput=catalog;
$("project").onchange=e=>requestPlan(example(e.target.value));
$("stay").onclick=()=>{$("replace").close();nextPlan=null;};
$("proceed").onclick=()=>{$("replace").close();if(nextPlan)replacePlan(nextPlan);nextPlan=null;};
$("import").onclick=()=>$("file").click();
$("file").onchange=async e=>{
  const file=e.target.files[0];
  if(!file) return;
  e.target.value="";
  try {
    if(file.size>512*1024) throw Error("План превышает предел Studio в 512 КБ");
    const plan=JSON.parse(await file.text());
    if(plan?.schema==="studio-world/1") throw Error("Это план карты. Откройте его через Ctrl + O в редакторе карты.");
    requestPlan(await recipes.expand(plan));
  } catch(err) {notice(err instanceof SyntaxError?"Не удалось прочитать JSON":err.message,true);}
};
// Resolve the same declarative inputs as the CLI. A late digest must not
// overwrite newer settings or enable saving a recipe with a stale preview.
let draft=null, draftId=0, delayed=0;
function scheduleDraft() {
  const id=++draftId, empty=$("biome").value==="empty";
  clearTimeout(delayed);
  draft=null;
  $("applyNew").disabled=$("recipeFile").disabled=true;
  $("seed").disabled=$("reroll").disabled=$("density").disabled=empty;
  $("quantity").value=empty?"0":$("density").value;
  $("reserveLabel").hidden=empty;
  $("numbers").textContent="Подбираем размещения…";
  delayed=setTimeout(async()=>{
    try {
      const recipe=recipes.landscape($("biome").value,$("seed").valueAsNumber,$("area").value*1,$("density").valueAsNumber);
      const next=await recipes.expand(recipe);
      if(id!==draftId) return;
      const canvas=$("draft"), v=studioViewport(next.L,data);
      const stage=v.bake(next.list,false,next.map);
      const camera=v.fitView(stage.extent,canvas.width,canvas.height,true);
      v.render(canvas,stage,camera,{grid:0});
      $("numbers").textContent=metres(next.L.side)+" × "+metres(next.L.side)+" м · шаг "+metres(next.L.cell)+" м · объектов "+next.list.length;
      draft={recipe,next};
      $("applyNew").disabled=$("recipeFile").disabled=false;
    } catch(error) {
      if(id!==draftId) return;
      $("numbers").textContent=error.message;
      const cv=$("draft");
      cv.getContext("2d").clearRect(0,0,cv.width,cv.height);
    }
  },115);
}
$("make").onclick=()=>{$("generator").showModal();scheduleDraft();};
$("closeNew").onclick=()=>$("generator").close();
$("generator").onclose=()=>{draftId++;clearTimeout(delayed);draft=null;};
for(const key of ["seed","biome","area","density"]) $(key).oninput=scheduleDraft;
$("reroll").onclick=()=>{
  $("seed").value=String((($("seed").valueAsNumber||0)+1)>>>0);
  scheduleDraft();
};
$("applyNew").onclick=()=>{
  if(!draft) return;
  const next=draft.next;
  $("generator").close();requestPlan(next);
};
$("recipeFile").onclick=()=>{
  if(!draft) return;
  download(JSON.stringify(draft.recipe,null,2)+"\n","studio-recipe.json");
};

function manual(saved) {
  $("helpText").hidden=saved;
  const count=state.list.filter(p=>L.byId.get(p.id).type==="object").length;
  $("transferHint").textContent=count ?
    (saved?"Проверьте загрузку studio-plan.json. ":"Выберите «Сохранить план». ")+
    "В редакторе карты откройте F1 → «План и сборка» → «Перенести из мастерской»."+
    (count<state.list.length?" Для переноса только окружения ("+count+" из "+state.list.length+") подтвердите пропуск игровых объектов.":"") :
    "В плане нет окружения для переноса. Для техники и игровых зданий соберите отдельную сцену.";
  $("saved").textContent="Поместите studio-plan.json в корень проекта и выполните команду в терминале из этой папки.";
  $("compile").textContent="python -B scripts/asset-studio.py library assemble studio-plan.json";
  $("copyCmd").textContent="Скопировать команду";
  $("manual").showModal();
  $("manual").scrollTop=0;
}
$("how").onclick=()=>manual(false);
$("dismiss").onclick=()=>$("manual").close();
$("copyCmd").onclick=()=>copyText($("compile"),$("copyCmd"));
async function copyText(target,b) {
  try {
    await navigator.clipboard.writeText(target.textContent);
    b.textContent="Скопировано";
  } catch {
    const range=document.createRange();range.selectNodeContents(target);
    const selection=window.getSelection();selection.removeAllRanges();selection.addRange(range);
    b.textContent="Выделено · Ctrl C";
  }
}

// The workshop edits physics. The shelf shows the actual source meshes and
// commands for kits that cannot be placed as a free-standing Studio object.
const familyTitles={foundry:"Foundry",rail:"Поезда",world:"Карты"};
const trainNames={RailDeck:"Открытая платформа",RailWagon:"Крытый вагон",RailBorer:"Проходчик",
  RailLoco:"Локомотив",Bogie:"Тележка"};
const mapNames={alpine:"Альпийский перевал",caldera:"Кальдера",kamenets:"Каменец",quarries:"Карьеры",
  "proving-ground-v2":"Полигон v2","ore-junction":"Рудный узел","basalt-rift":"Базальтовый разлом",
  "wind-ridge":"Ветреный хребет",km:"Километровый участок"};
const nameOf = r=>r.family==="rail"?(trainNames[r.id]||r.id):r.family==="world"?(mapNames[r.id]||r.id):(r.title||r.id);
let group="foundry", showing=null;
function cover(entry,cls) {
  if(entry.preview) {
    const pic=el("img",cls);pic.src=entry.preview;pic.alt=nameOf(entry);
    return pic;
  }
  // A world-kit descriptor is a list of render owners. Avoid presenting a
  // fabricated thumbnail, especially for a map without a game capture.
  const badge=el("div",cls+" inventory");
  const f=entry.family;
  if(f==="world") {
    const values=Object.entries(entry.owners||{}).sort((a,b)=>b[1]-a[1]).slice(0,9);
    if(values.length) {
      const bars=el("div","bars");
      for(const [key,num] of values) {
        const bar=el("i");bar.style.height=(4+92*Math.sqrt(num/values[0][1]))+"%";bar.title=key+" · "+num;bars.append(bar);
      }
      badge.append(bars);
    }
    badge.append(el("small","","WKM3"));
  } else {
    badge.append(el("strong","",entry.callsign || (f==="rail"?"RSH1":"VXM2")));
    if(entry.dims) badge.append(el("small","",entry.dims.join(" × ")));
  }
  return badge;
}
function shelfInfo(r) {
  const box=$("assetInfo"); box.replaceChildren(); box.scrollTop=0;
  if(!r) {box.append(el("p","blank","Измените запрос или откройте другой раздел."));return;}
  const key=r.id, f=r.family;
  const id=el("div","type",familyTitles[f]+"   /   "+key);
  box.append(id,el("h2","",nameOf(r)),cover(r,"showpiece"));
  if(r.missing.length) {
    box.append(el("p","caution","Не найдено файлов — "+r.missing.length));
  } else {
    const count = Number.isInteger(r.triangles) ? r.triangles.toLocaleString("ru")+" треугольников" : "";
    const facts = [];
    if(r.envelope_m) facts.push(r.envelope_m.map(x=>Number(x).toLocaleString("ru",{maximumFractionDigits:2})).join(" × ")+" м");
    if(r.mm) facts.push("Ячейка "+r.mm+" мм");
    if(count) facts.push(count);
    if(facts.length) box.append(el("p","dim",facts.join(" · ")));
    if(r.owners) {
      const counts=Object.values(r.owners);
      const total=counts.reduce((a,b)=>a+b,0);
      box.append(el("p","dim","Привязано блоков — "+total+" · Модулей — "+counts.length));
      box.append(el("p","desc","Столбцы показывают количество блоков по типу внешней модели."));
    }
    const entry=f==="foundry"&&data.items.find(x=>x.kind===key);
    const action=entry?"План сохранит тип машины Foundry, положение, сторону и поворот. В Classic физическая форма отличается.":
      f==="foundry"?"У модели свой шаблон креплений. Команда соберёт её отдельной игровой сценой.":
      f==="rail"?"Модель используется в составе на рельсах. Команда строит набор контрольных видов.":
      "Команда собирает комплект 3D-моделей для готовой карты.";
    if(entry) {
      box.append(button("Выбрать для установки",()=>{$("warehouse").close();prepare(entry.id);},
                        "plus","primary"));
    }
    box.append(el("p","desc",action));
    if(f==="rail" && key==="Bogie")
      box.append(el("p","desc","Тележка входит в каждый из четырёх типов. Для осмотра выбран локомотив."));
    const command=f==="rail"?"python -B scripts/rail_review.py "+(key==="Bogie"?"RailLoco":key)+" --out out/rail":
      f==="foundry"?"python -B scripts/asset-studio.py library stock "+key+" --out out/studio-"+key:
        "python -B scripts/asset-studio.py world-build "+r.files[0]+" --jobs 1 --out out/studio-"+key;
    const pre=el("pre","",command);
    const copy=button("Скопировать команду",()=>copyText(pre,copy),"copy");
    box.append(pre,copy);
  }
  const files=el("details");
  files.open=r.missing.length>0;
  files.append(el("summary","","Исходные файлы"));
  for(const path of r.files) files.append(el("div",r.missing.includes(path)?"caution":"path",path));
  box.append(files);
}
function shelf() {
  const list=$("results"),tabs=$("libraryTabs");
  list.replaceChildren();tabs.replaceChildren(); list.scrollTop=0;
  for(const [key,name] of Object.entries(familyTitles)) {
    const count=data.resources.filter(v=>v.family===key).length;
    const b=button(name+" · "+count,()=>{group=key;$("assetSearch").value="";shelf();});
    active(b,key===group);tabs.append(b);
  }
  const q=$("assetSearch").value.trim().toLocaleLowerCase("ru");
  const matches=data.resources.filter(r=>r.family===group&&[nameOf(r),r.id,r.callsign].join(" ").toLocaleLowerCase("ru").includes(q));
  if(!matches.includes(showing)) showing=matches.find(r=>r.preview)||matches[0];
  if(!matches.length) list.append(el("p","blank","Совпадений нет"));
  for(const item of matches) {
    const b=button("",()=>{
      showing=item;
      for(const node of list.children) active(node,node===b);
      shelfInfo(item);
      if(window.innerWidth<745) $("assetInfo").scrollIntoView({block:"nearest"});
    },null,"card");
    b.append(cover(item,"tile"),el("span","",nameOf(item)));
    b.setAttribute("aria-label",nameOf(item));active(b,item===showing);
    list.append(b);
  }
  shelfInfo(showing);
}
$("assets").onclick=()=>{shelf();$("warehouse").showModal();};
$("assetSearch").oninput=shelf;
$("closeShelf").onclick=()=>$("warehouse").close();

function download(payload,filename) {
  const link=document.createElement("a");
  link.download=filename; link.href=URL.createObjectURL(new Blob([payload],{type:"application/json"}));
  document.body.append(link);link.click();link.remove();setTimeout(()=>URL.revokeObjectURL(link.href),15000);
}
$("export").onclick=()=>{
  const payload=L.write(state.list,state.map);
  download(payload,"studio-plan.json");
  pristine=payload;$("dirty").hidden=true;
  manual(true);
};
document.addEventListener("keydown",e=>{
  if(e.target.matches("input,select,textarea") || document.querySelector("dialog[open]")) return;
  if(e.key==="Escape") {cancelDrag();select(-1);return;}
  if(gesture || e.altKey || e.repeat&&!e.key.startsWith("Arrow")) return;
  if(e.ctrlKey || e.metaKey) {
    if(e.code==="KeyZ") e.shiftKey?travel(future,past):travel(past,future);
    else if(e.code==="KeyY") travel(future,past);
    else if(e.code==="KeyS") $("export").click();
    else return;
  } else if(e.code==="KeyF") fit();
  else if(e.code==="KeyR") rotate(e.shiftKey?-1:1);
  else if(e.code==="KeyD" && chosen()) autoAdd();
  else if(e.key==="Delete") remove();
  else if(e.key.startsWith("Arrow") && !pending && chosen()) {
    const at=chosen().at.slice(), along=e.key==="ArrowLeft"||e.key==="ArrowRight"?0:1;
    const sign=e.key==="ArrowRight"||e.key==="ArrowDown"?1:-1;
    at[along]+=sign*(e.shiftKey?1:Number($("snap").value));modify({...chosen(),at});
  } else return;
  e.preventDefault();
});
new ResizeObserver(()=>{ if(!resized){fit();resized=true;}else repaint(); }).observe(port);
catalog();
replacePlan(example("harbor"));
})();

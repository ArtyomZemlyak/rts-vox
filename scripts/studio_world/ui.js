/* The renderer owns camera, picking and previews. Only accepted plans enter history. */
(function (root) {
  "use strict";
  const SCHEMA = "studio-world/1", LIMIT = 512, POINTS = 512;
  const names = {
    raise:"Поднять", lower:"Опустить", flatten:"Выровнять", smooth:"Сгладить",
    paint:"Покрытие", pond:"Пруд", river:"Река", grass:"Трава", forest:"Лес",
    place:"Установка", erase:"Ластик"
  };
  const families = {
    tree:"Деревья", rock:"Камни", bank:"Берега", wall:"Стены", plant:"Растения",
    building:"Здания", industry:"Промышленность", decoration:"Детали"
  };
  const tools = [
    ["kit","Элементы",["place"]], ["terrain","Рельеф",["raise","lower","flatten","smooth"]],
    ["paint","Грунт",["paint"]], ["water","Вода",["pond","river"]],
    ["grass","Трава",["grass"]], ["forest","Деревья",["forest","place"]], ["erase","Ластик",["erase"]]
  ];
  const has = (obj,key) => Object.prototype.hasOwnProperty.call(obj,key);
  const clamp = (n,lo,hi) => Math.max(lo,Math.min(n,hi));
  const water = k => k === "river" || k === "pond";
  const adjustable = k => water(k) || k === "flatten";
  const radiusMax = k => water(k) ? 200 : 700;
  const maxY = p => Math.min(p.maxLevel ?? 960, p.size[1]-1);
  const same = (a,b) => !!a && !!b && a[0] === b[0] && a[1] === b[1];
  const dist = (a,b) => Math.hypot(a[0]-b[0],a[1]-b[1]);
  const metres = dm => (dm/10).toFixed(1).replace(/\.0$/,"").replace(".",",");
  const numeric = (n,min,max) => Number.isSafeInteger(n) && n >= min && n <= max;
  const keys = (obj,list) => obj && typeof obj === "object" && !Array.isArray(obj)
    && Object.keys(obj).length === list.length && list.every(key => has(obj,key));
  const inMap = (p,x,z) => numeric(x,0,p.size[0]-1) && numeric(z,0,p.size[2]-1);
  function validCommand(c,p) {
    if (!c || typeof c.kind !== "string" || !has(names,c.kind) || c.kind === "erase") return false;
    const k = c.kind;
    if (k === "place" || k === "forest") {
      if (typeof c.model !== "string" || !has(p.models,c.model)) return false;
      if (k === "place") return keys(c,["kind","model","x","z","yaw","scale"])
        && inMap(p,c.x,c.z) && numeric(c.yaw,0,3) && numeric(c.scale,1,3);
      if (p.models[c.model].family !== "tree") return false;
    }
    const fields = ["kind","points","radius","strength","delta","level","material"];
    if (k === "forest") fields.push("model");
    return keys(c,fields) && Array.isArray(c.points)
      && numeric(c.points.length,k === "river" ? 2 : 1,POINTS)
      && c.points.every(pt => Array.isArray(pt) && pt.length === 2 && inMap(p,pt[0],pt[1]))
      && (k !== "river" || c.points.some(pt => !same(pt,c.points[0])))
      && numeric(c.radius,1,radiusMax(k)) && numeric(c.strength,k === "grass" ? 0 : 1,100)
      && numeric(c.delta,1,maxY(p)) && numeric(c.level,1,maxY(p))
      && Number.isSafeInteger(c.material) && p.materials.some(m => m.id === c.material);
  }
  function validate(plan,p) {
    if (!keys(plan,["schema","source","commands"]) || plan.schema !== SCHEMA ||
        !Array.isArray(plan.commands)) throw Error("Откройте план карты Studio World версии 1.");
    if (plan.source !== p.source) throw Error("План относится к другой исходной карте.");
    if (plan.commands.length > LIMIT) throw Error("В плане больше " + LIMIT + " действий.");
    plan.commands.forEach((c,i) => {
      if (!validCommand(c,p)) throw Error("Проверьте параметры действия №" + (i+1) + ".");
    });
    return plan.commands;
  }
  const planOf = (project,commands) => ({schema:SCHEMA,source:project.source,commands});
  function history(project,bridge) {
    let now, saved;
    const past = [], future = [];
    function apply(next) {
      bridge.set(next);
      now = next;
    }
    function open(plan) {
      apply(validate(plan,project));
      saved = now;
      past.length = future.length = 0;
    }
    function commit(next) {
      const old = now;
      apply(next);
      if (past.length === LIMIT) past.shift();
      past.push(old);
      future.length = 0;
    }
    function move(from,to) {
      if (!from.length) return;
      const old = now;
      apply(from[from.length-1]);
      to.push(old);
      from.pop();
    }
    open(planOf(project, project.commands ?? []));
    return {
      get current(){ return now; },
      get dirty(){ return saved !== now; },
      get canUndo(){ return past.length !== 0; },
      get canRedo(){ return future.length !== 0; },
      plan: () => planOf(project,now),
      saved: () => { saved = now; },
      undo: () => move(past,future),
      redo: () => move(future,past),
      open,
      add(c) {
        if (now.length >= LIMIT) throw Error("Лимит действий исчерпан. Удалите ненужную правку.");
        if (!validCommand(c,project)) throw Error("Проверьте положение и параметры инструмента.");
        commit(now.concat(c));
      },
      remove(i) {
        if (!numeric(i,0,now.length-1)) throw Error("Выберите собственную правку на карте.");
        commit(now.slice(0,i).concat(now.slice(i+1)));
      }
    };
  }

  function mount({canvas,bridge,project:p}) {
    const el = id => document.getElementById(id);
    const make = (tag,cls="",text="") => {
      const node = document.createElement(tag);
      if (cls) node.className = cls;
      if (text) node.textContent = text;
      return node;
    };
    function icon(name) {
      const ns = "http://www.w3.org/2000/svg";
      const pic = document.createElementNS(ns,"svg"), use = document.createElementNS(ns,"use");
      pic.setAttribute("aria-hidden","true");
      use.setAttribute("href","#i-"+name);
      pic.append(use);
      return pic;
    }
    function button(title,action,symbol,caption) {
      const b=make("button");
      b.title=title;
      b.setAttribute("aria-label",title);
      if (symbol) b.append(icon(symbol));
      if (caption) b.append(make("span","",caption));
      b.onclick=action;
      return b;
    }
    const on = (button,pressed) => button.setAttribute("aria-pressed",String(pressed));
    const write = (node,s) => { if (node.textContent !== s) node.textContent = s; };
    let timer;
    function notify(message,error=false,command="") {
      clearTimeout(timer);
      el("message").textContent=String(message);
      el("command").hidden=!command;
      el("command").textContent=command;
      el("notice").classList.toggle("error",error);
      el("notice").hidden=false;
      if (!error) timer=setTimeout(() => { el("notice").hidden=true; },command ? 14000 : 5200);
    }
    function report(e) { notify(e?.message || String(e),true); }
    el("dismiss").onclick=() => { el("notice").hidden=true; };
    let log;
    try { log=history(p,bridge); } catch (e) { report(e); throw e; }
    el("name").textContent=p.name;
    el("name").title=p.name;
    el("dimensions").textContent=metres(p.size[0])+" × "+metres(p.size[2])+" м";
    document.title=p.name+" · Voxel Studio";
    el("models").href=p.href;
    const models=Object.entries(p.models);
    const trees=models.filter(([,m]) => m.family==="tree");
    // Interleave categories on the first screen, keeping catalogue order within each.
    const entries=[];
    const rest=models.slice();
    for (const family of Object.keys(families)) {
      const i=rest.findIndex(([,m])=>m.family===family);
      if (i>=0) entries.push(...rest.splice(i,1));
    }
    entries.push(...rest);
    let model=entries[0]?.[0], tree=trees[0]?.[0], material=p.materials[0]?.id;
    const choices = {terrain:"raise",water:"pond",forest:"forest"};
    const settings={};
    for (const k of Object.keys(names)) {
      settings[k]={
        radius:water(k)?40 : k==="forest"?160 : 120,
        strength:k==="forest"?36 : k==="grass"?70 : k==="smooth"?50 : 100,
        delta:Math.min(water(k)?7:10,maxY(p)),level:Math.max(1,Math.round(maxY(p)/2)),auto:true
      };
    }
    let group = model ? "kit" : "terrain", kind=model ? "place" : "raise";
    let scale=1,yaw=0,pan=false,space=false,busy=false;
    let pointer=null, gesture=null, hovered=null, draft=null;
    let request=0, pendingMove=null, tip="";
    const actions=el("tools"), props=el("properties"), library=el("library");
    const single = () => group==="forest" ? tree : model;
    const value = () => settings[kind];
    const label = () => kind==="place" ? p.models[single()]?.name || "Установка" :
      kind==="paint" ? p.materials.find(m=>m.id===material)?.name || names.paint : names[kind];
    const dims = (m,k=1) => m.size.map(v=>metres(v*k)).join(" × ")+" м";
    const showHint = s => write(el("hint"),s);
    const attached=() => !!draft || !!gesture;
    const modes = tools.map(([key,title],i)=>{
      const b=button(title+" · "+(i+1),()=>choose(key),key,title);
      b.disabled=(key==="kit" && !entries.length) || (key==="forest" && !trees.length)
        || (!p.materials.length && key!=="kit" && key!=="erase");
      actions.append(b);
      return b;
    });
    function present() {
      const editing=attached();
      el("undo").disabled=editing || !log.canUndo;
      el("redo").disabled=editing || !log.canRedo;
      el("save").disabled=el("open").disabled=editing;
      el("export").disabled=busy || editing;
      el("dirty").hidden=!log.dirty;
      write(el("usage"),"Действия  "+log.current.length+" / "+LIMIT);
      el("draft").hidden=!draft;
      if (draft) {
        const pts=draft.points;
        const length=pts.slice(1).reduce((n,pt,i)=>n+dist(pt,pts[i]),0);
        write(el("length"),"Река · "+pts.length+" т. · "+metres(length)+" м");
        el("finish").disabled=pts.length<2;
      }
    }
    function toolHint() {
      if (pan || space) return "ЛКМ · перемещение карты";
      if (kind==="place") return (group==="forest" ? "ЛКМ · посадить" : "ЛКМ · установить")+"　 R · поворот　 [ ] · размер";
      if (kind==="erase") return "ЛКМ · убрать свою правку целиком";
      if (kind==="river") return draft ? "ЛКМ · добавить точку　 Enter · завершить　 Esc · отменить" : "Укажите начало реки на карте";
      return "ЛКМ · провести кистью　 [ ] · радиус　 Пробел · сдвиг";
    }
    function mode() {
      on(el("draw"),!pan);
      on(el("pan"),pan);
      canvas.classList.toggle("hand",pan||space);
      write(el("active"),label());
      tip=toolHint();
      showHint(tip);
    }
    function choose(key,chosen) {
      if (gesture) return;
      if (draft) { notify("Завершите реку клавишей Enter или отмените её по Esc."); return; }
      const i=tools.findIndex(v=>v[0]===key);
      if (i<0 || modes[i].disabled) return;
      if (el("workspace").classList.contains("folded")) fold();
      group=key;
      kind=chosen || choices[key] || tools[i][2][0];
      choices[key]=kind;
      pan=false;
      modes.forEach((b,j)=>on(b,j===i));
      el("title").textContent=tools[i][1];
      const switches=el("switches");
      switches.replaceChildren();
      switches.className=key;
      if (tools[i][2].length>1) for (const op of tools[i][2]) {
        const title=key==="forest" ? (op==="place" ? "Посадить" : "Лес") : names[op];
        const b=button(title,()=>choose(key,op),op==="place"?"tree":op,title);
        on(b,op===kind);
        switches.append(b);
      }
      el("filter").hidden=key!=="kit";
      fillLibrary();
      properties();
      mode();
      preview();
    }

    const family=el("family"), search=el("find");
    family.add(new Option("Все категории",""));
    for (const [key,title] of Object.entries(families)) {
      if (entries.some(([,m])=>m.family===key)) family.add(new Option(title,key));
    }
    family.onchange=search.oninput=fillLibrary;
    const pending=new WeakMap();
    function thumbnail(pic) {
      const item=pending.get(pic);
      if (!item) return;
      pending.delete(pic);
      let url=item.def.thumb;
      if (!url && !item.paint) {
        try { url=bridge.thumbnail?.(item.key); } catch (_) { return; }
      }
      if (typeof url !== "string" || !url.startsWith("data:image/")) return;
      const image=make("img");
      image.alt="";
      image.draggable=false;
      image.decoding="async";
      image.onload=()=>pic.replaceChildren(image);
      image.src=url;
    }
    const observer = typeof IntersectionObserver === "function"
      ? new IntersectionObserver(changes=>{
          for (const c of changes) if (c.isIntersecting) {
            observer.unobserve(c.target);
            thumbnail(c.target);
          }
        },{root:library,rootMargin:"110px"}) : null;
    function fillLibrary() {
      observer?.disconnect();
      library.replaceChildren();
      const paint=kind==="paint";
      const show=group==="kit" || group==="forest" || paint;
      library.hidden=el("count").hidden=!show;
      if (!show) return;
      const term=search.value.trim().toLocaleLowerCase("ru");
      const rows=paint ? p.materials.map(m=>[m.id,m]) : group==="forest" ? trees :
        entries.filter(([,m])=>(!family.value || m.family===family.value) &&
          (!term || m.name.toLocaleLowerCase("ru").includes(term)));
      write(el("count"),String(rows.length));
      if (!rows.length) library.append(make("p","","Нет совпадений. Смените категорию или очистите поиск."));
      const list=document.createDocumentFragment();
      for (const [key,m] of rows) {
        const caption=paint ? m.name : m.name+" · "+dims(m);
        const b=button(caption,()=>{
          if (gesture) return;
          if (paint) material=key;
          else if (group==="forest") tree=key;
          else model=key;
          const was=library.querySelector('[aria-pressed="true"]');
          if(was) on(was,false);
          on(b,true);
          pan=false;
          properties();
          mode();
          preview();
        });
        b.className=paint ? "item material" : "item";
        on(b,key===(paint ? material : single()));
        const pic=make("span","art");
        const fallback={tree:"tree",rock:"terrain",plant:"grass",bank:"water",wall:"wall"};
        pic.append(icon(paint ? "paint" : fallback[m.family] || "cube"));
        b.append(pic,make("span","label",m.name));
        if (!paint) b.append(make("small","",(families[m.family] || "Элемент")+" · "+metres(m.size[1])+" м"));
        list.append(b);
        pending.set(pic,{key,def:m,paint});
        if (observer) observer.observe(pic); else thumbnail(pic);
      }
      library.append(list);
      library.scrollTop=0;
    }

    function metric(key,label,lo,hi,unit) {
      const opt=value(), row=make("div","range"), heading=make("label"), read=make("span","measure");
      const number=make("input"), range=make("input");
      const divisor=unit==="м"?10:1;
      number.type="number";
      number.min=String(lo/divisor);
      number.max=String(hi/divisor);
      number.step=String(1/divisor);
      number.inputMode="decimal";
      range.type="range";
      range.min=String(lo);
      range.max=String(hi);
      range.step="1";
      range.setAttribute("aria-label",label);
      const sync=()=>{
        range.value=String(opt[key]);
        range.setAttribute("aria-valuetext",String(opt[key]/divisor)+" "+unit);
        number.value=String(opt[key]/divisor);
      };
      const change=n=>{
        if (Number.isFinite(n)) opt[key]=clamp(Math.round(n),lo,hi);
        sync();
        preview();
      };
      range.oninput=()=>change(range.valueAsNumber);
      number.onchange=()=>change(number.valueAsNumber*divisor);
      number.onblur=sync;
      number.onkeydown=e=>{ if(e.key==="Enter") number.blur(); };
      sync();
      read.append(number,make("small","",unit));
      heading.append(make("span","",label),read);
      row.append(heading,range);
      props.append(row);
    }
    function row(label) {
      const r=make("div","row"), control=make("div","triple");
      r.append(make("span","",label),control);
      props.append(r);
      return control;
    }
    function summary(title,line) {
      const box=make("div","summary");
      box.append(make("h3","",title),make("p","",line));
      props.append(box);
    }
    function placement() {
      const m=p.models[single()];
      summary(m.name,dims(m,scale));
      const sizes=row("Размер");
      for (let k=1;k<=3;k++) {
        const b=button("Размер ×"+k,()=>resize(k),null,"×"+k);
        on(b,k===scale);
        sizes.append(b);
      }
      const turns=row("Поворот");
      const left=button("Повернуть на −90° · Shift R",()=>rotate(-1),"turn");
      left.firstChild.classList.add("flip");
      turns.append(left,make("output","",yaw*90+"°"),button("Повернуть на +90° · R",()=>rotate(1),"turn"));
    }
    function properties() {
      props.replaceChildren();
      if (kind==="place") { placement(); return; }
      if (kind==="erase") {
        summary("Удаление правки","Наведите на элемент или мазок и нажмите ЛКМ. Исходная карта защищена.");
        const target=make("p","","Выберите правку на карте");
        target.id="eraseTarget";
        props.append(target);
        return;
      }
      if (kind==="forest") summary(p.models[tree].name,"Кисть леса");
      if (kind==="paint") props.append(make("h3","",label()));
      metric("radius","Радиус",1,radiusMax(kind),"м");
      if (kind==="raise" || kind==="lower" || water(kind)) {
        metric("delta",water(kind) ? "Глубина" : "Шаг высоты",1,maxY(p),"м");
      }
      if (!water(kind)) {
        const density=kind==="forest" || kind==="grass";
        metric("strength",density?"Плотность":"Сила",kind==="grass"?0:1,100,"%");
      }
      if (adjustable(kind)) {
        const auto=make("input"), field=make("label","check");
        auto.type="checkbox";
        auto.checked=value().auto;
        auto.onchange=()=>{
          value().auto=auto.checked;
          if (!auto.checked && draft) value().level=draft.first;
          properties();
          preview();
        };
        field.append(auto,document.createTextNode("Высота по первому клику"));
        props.append(field);
        if (!auto.checked) metric("level",water(kind) ? "Уровень воды" : "Высота",1,maxY(p),"м");
      }
      if (kind==="river") props.append(make("p","","Задайте русло точками. Завершите двойным щелчком или клавишей Enter."));
      if (kind==="grass") {
        const wipe=button("Убрать траву кистью",()=>{
          value().strength=value().strength ? 0 : 70;
          properties();
          preview();
        },"erase","Убрать траву");
        wipe.className="edge";
        on(wipe,!value().strength);
        props.append(wipe);
      }
      if (group==="terrain" || group==="paint") props.append(make("p","","Шаг сетки · "+metres(p.cell)+" м"));
    }
    function resize(k) {
      scale=clamp(k,1,3);
      properties();
      preview();
    }
    function rotate(n) {
      if (kind!=="place" || gesture) return;
      yaw=(yaw+n+4)%4;
      properties();
      preview();
    }
    function adjust(direction) {
      if (gesture || kind==="erase") return;
      if (kind==="place") { resize(scale+direction); return; }
      const opt=value(), step=Math.max(1,Math.round(opt.radius*0.1));
      opt.radius=clamp(opt.radius+direction*step,1,radiusMax(kind));
      properties();
      preview();
    }

    function pick(pt) {
      if (!pt || pt[0]<0 || pt[1]<0 || pt[0]>=canvas.clientWidth || pt[1]>=canvas.clientHeight) return null;
      const q=bridge.pick(pt[0],pt[1]);
      if (!q || ![q.x,q.y,q.z].every(Number.isFinite)) return null;
      const x=Math.round(q.x), z=Math.round(q.z);
      if (!inMap(p,x,z)) return null;
      return {x,y:Math.round(q.y),z,index:q.index};
    }
    const coord=q=>[q.x,q.z];
    const level=q=>clamp(q.y,1,maxY(p));
    function place(q) {
      return {kind:"place",model:single(),x:q.x,z:q.z,yaw,scale};
    }
    function stroke(first,points) {
      const {radius,strength,delta,auto,level}=value();
      const c={kind,points,radius,strength,delta,level:adjustable(kind) && auto ? first : level,material};
      if (kind==="forest") c.model=tree;
      return c;
    }
    function preview() {
      const q=hovered;
      if (pan || space || (gesture && gesture.type==="nav")) {
        bridge.cursor(null);
      } else if (draft) {
        const points=draft.points.slice();
        if (q && points.length<POINTS && !same(coord(q),points[points.length-1])) points.push(coord(q));
        bridge.cursor(stroke(draft.first,points));
      } else if (!q || kind==="erase") {
        bridge.cursor(null);
      } else if (kind==="place") {
        bridge.cursor(place(q));
      } else if (gesture?.type==="stroke") {
        bridge.cursor({...gesture.command,points:gesture.command.points.slice()});
      } else {
        bridge.cursor(stroke(level(q),[coord(q)]));
      }
    }
    function locate(q) {
      hovered=q;
      const coords=q ? "X "+metres(q.x)+"　 Z "+metres(q.z)+"　 Y "+metres(q.y)+" м" : "X —　 Z —　 Y —";
      write(el("coords"),coords);
      if (kind==="erase") {
        const c=q && numeric(q.index,0,log.current.length-1) && log.current[q.index];
        const what=c && ("№"+(q.index+1)+" · "+(c.model?p.models[c.model].name:names[c.kind]));
        write(el("eraseTarget"),what || "Выберите правку на карте");
        showHint(what && !pan && !space ? "Убрать "+what : tip);
      }
    }
    function change(fn) {
      try {
        fn();
        el("notice").hidden=true;
      } catch (e) {
        report(e);
        return false;
      } finally { present(); }
      return true;
    }
    function addPoint(q) {
      if (!draft) draft={first:level(q),points:[]};
      const pts=draft.points;
      if (pts.length===POINTS) { notify("Достигнут предел точек. Завершите реку клавишей Enter."); return; }
      if (!same(pts[pts.length-1],coord(q))) pts.push(coord(q));
      present();
      mode();
      preview();
    }
    function endDraft() {
      draft=null;
      present();
      mode();
      preview();
    }
    function finish() {
      if (!draft || gesture || draft.points.length<2) return;
      if (change(()=>log.add(stroke(draft.first,draft.points)))) endDraft();
    }
    function popPoint() {
      if (!draft || gesture) return;
      draft.points.pop();
      if (!draft.points.length) endDraft();
      else { present(); preview(); }
    }
    function historyMove(forward) {
      if (gesture) return;
      if (draft) { if(!forward) popPoint(); return; }
      if (change(forward?log.redo:log.undo)) {
        locate(pick(pointer));
        preview();
      }
    }

    function updateScale() {
      const metres100=bridge.scale(), box=el("scale");
      box.hidden=!(metres100>0 && Number.isFinite(metres100));
      if (box.hidden) return;
      const base=10**Math.floor(Math.log10(metres100));
      const units=[1,2,5,10].map(n=>n*base).reduce((best,m)=>
        Math.abs(m-metres100)<Math.abs(best-metres100) ? m : best);
      write(box.firstElementChild,Number(units.toPrecision(3)).toLocaleString("ru-RU",{maximumFractionDigits:4})+" м");
      box.lastElementChild.style.width=(100*units/metres100)+"px";
    }
    function refreshCamera() {
      updateScale();
      locate(pick(pointer));
      preview();
    }
    function camera(fn) {
      if (gesture) return;
      fn();
      requestAnimationFrame(refreshCamera);
    }
    function zoom(dy,pt) {
      camera(()=>bridge.zoom(dy,...(pt || [canvas.clientWidth/2,canvas.clientHeight/2])));
    }
    function fold() {
      const folded=el("workspace").classList.toggle("folded");
      el("fold").setAttribute("aria-expanded",String(!folded));
      const name=folded?"Показать настройки":"Скрыть настройки";
      el("fold").setAttribute("aria-label",name);
      el("fold").title=name+" · I";
      requestAnimationFrame(refreshCamera);
    }
    function hand(v) {
      if (gesture) return;
      pan=v;
      mode();
      preview();
    }
    function local(e) {
      const rect=canvas.getBoundingClientRect();
      return [e.clientX-rect.left,e.clientY-rect.top];
    }
    function appendStroke(g,q,force) {
      const c=g.command, pts=c.points, at=coord(q), last=pts[pts.length-1];
      if (same(last,at) || (!force && dist(last,at)<g.step)) return;
      // Thin a very long stroke without dropping the start or its moving tip.
      if (pts.length>=POINTS) {
        c.points=pts.filter((_,i)=>i%2===0);
        g.step*=2;
      }
      c.points.push(at);
    }
    function move(pt,final=false) {
      pointer=pt;
      const g=gesture;
      if (g?.type==="nav") {
        const dx=pt[0]-g.last[0], dy=pt[1]-g.last[1];
        if (dx || dy) {
          if (g.orbit) bridge.orbit(dx,dy); else bridge.pan(dx,dy);
          g.last=pt;
          updateScale();
        }
        return;
      }
      const hit=pick(pt);
      locate(hit);
      if (hit && g?.type==="stroke") appendStroke(g,hit,final);
      preview();
    }
    function clearPending() {
      if (request) cancelAnimationFrame(request);
      request=0;
      pendingMove=null;
    }
    function release() {
      if (!gesture) return;
      const id=gesture.id;
      gesture=null;
      if (canvas.hasPointerCapture(id)) canvas.releasePointerCapture(id);
      canvas.classList.remove("dragging");
      present();
    }
    function cancelGesture() {
      clearPending();
      release();
      locate(null);
      preview();
    }
    canvas.oncontextmenu=e=>e.preventDefault();
    canvas.addEventListener("pointerdown",e=>{
      if (gesture || !e.isPrimary || e.button>2) return;
      e.preventDefault();
      clearPending();
      canvas.focus({preventScroll:true});
      const pt=pointer=local(e), id=e.pointerId;
      if (e.button!==0 || space || pan) {
        gesture={id,type:"nav",orbit:e.button===2,last:pt};
        canvas.classList.add("dragging");
        locate(null);
      } else {
        const q=pick(pt);
        locate(q);
        if (!q) { preview(); return; }
        if (kind==="place" || kind==="erase" || kind==="river") {
          gesture={id,type:kind,index:q.index,at:pt};
        } else {
          const command=stroke(level(q),[coord(q)]);
          gesture={id,type:"stroke",command,step:Math.max(1,Math.min(p.cell,command.radius/3))};
        }
      }
      canvas.setPointerCapture(id);
      present();
      preview();
    });
    canvas.addEventListener("pointermove",e=>{
      if (!e.isPrimary || (gesture && gesture.id!==e.pointerId)) return;
      pendingMove=local(e);
      if (!request) request=requestAnimationFrame(()=>{
        request=0;
        const pt=pendingMove;
        pendingMove=null;
        if (pt) move(pt);
      });
    });
    canvas.addEventListener("pointerup",e=>{
      const g=gesture;
      if (!g || g.id!==e.pointerId) return;
      const step=pendingMove;
      clearPending();
      if (step && g.type==="stroke") move(step);
      const pt=local(e);
      move(pt,true);
      const hit=hovered;
      release();
      if (g.type==="stroke") change(()=>log.add(g.command));
      else if (hit && g.type==="place") change(()=>log.add(place(hit)));
      else if (hit && g.type==="river") addPoint(hit);
      else if (hit && g.type==="erase" && dist(pt,g.at)<=6 && g.index===hit.index) {
        change(()=>log.remove(hit.index));
      }
      locate(pick(pt));
      preview();
    });
    for (const event of ["pointercancel","lostpointercapture"]) {
      canvas.addEventListener(event,e=>{ if (gesture?.id===e.pointerId) cancelGesture(); });
    }
    canvas.addEventListener("pointerleave",()=>{
      if (gesture) return;
      clearPending();
      pointer=null;
      locate(null);
      preview();
    });
    canvas.addEventListener("dblclick",e=>{
      if (e.button===0 && draft && !pan && !space) finish();
    });
    canvas.addEventListener("wheel",e=>{
      e.preventDefault();
      if (!e.deltaY || gesture) return;
      pointer=local(e);
      const dy=e.deltaY*(e.deltaMode===1?16:e.deltaMode===2?canvas.clientHeight:1);
      zoom(dy,pointer);
    },{passive:false});
    window.addEventListener("blur",()=>{
      space=false;
      pointer=null;
      cancelGesture();
      mode();
    });
    if (typeof ResizeObserver==="function") new ResizeObserver(()=>requestAnimationFrame(refreshCamera)).observe(canvas);
    else window.addEventListener("resize",refreshCamera);

    const cli="python scripts/asset-studio.py world build ПЛАН --out out/map";
    function save() {
      if (attached()) return;
      try {
        const a=document.createElement("a");
        const file=new Blob([JSON.stringify(log.plan())+"\n"],{type:"application/json"});
        const url=URL.createObjectURL(file);
        a.href=url;
        a.download="world-plan.json";
        document.body.append(a);
        try { a.click(); } finally {
          a.remove();
          setTimeout(()=>URL.revokeObjectURL(url),30000);
        }
        log.saved();
        present();
        notify("План подготовлен. Команда сборки карты",false,cli);
      } catch(e) { report(e); }
    }
    function browse() {
      if (!attached()) el("file").click();
    }
    let ticket=0;
    el("file").onchange=async e=>{
      const file=e.target.files[0];
      e.target.value="";
      if (!file) return;
      const id=++ticket;
      try {
        if (file.size>16*1024*1024) throw Error("Размер плана превышает 16 МБ.");
        const raw=await file.text();
        if (ticket!==id || attached()) return;
        let data;
        try { data=JSON.parse(raw.replace(/^\uFEFF/,"")); }
        catch { throw Error("Не удалось прочитать JSON. Проверьте формат файла."); }
        validate(data,p);
        if (log.dirty && !window.confirm("Заменить несохранённые правки загружаемым планом?")) return;
        if (change(()=>log.open(data))) {
          notify("План открыт · "+file.name);
          refreshCamera();
        }
      } catch(e) { report(e); }
    };
    if (typeof bridge.exportGame==="function") {
      el("export").hidden=false;
      el("export").onclick=async()=>{
        if (busy || attached()) return;
        const plan=log.plan();
        busy=true;
        el("export").textContent="Сборка…";
        present();
        try {
          const result=await bridge.exportGame(plan);
          notify(String(result || "Карта собрана")+(plan.commands!==log.current ? " · В плане уже есть другие правки" : ""));
        } catch(e) { report(e); }
        finally {
          busy=false;
          el("export").textContent="Собрать карту";
          present();
        }
      };
    }
    const sheet=el("helpSheet");
    function help() {
      if (gesture) return;
      sheet.showModal();
    }
    el("help").onclick=help;
    el("closeHelp").onclick=()=>sheet.close();
    el("finish").onclick=finish;
    el("cancel").onclick=endDraft;
    el("back").onclick=popPoint;
    el("fold").onclick=fold;
    el("pan").onclick=()=>hand(true);
    el("draw").onclick=()=>hand(false);
    el("top").onclick=()=>camera(()=>bridge.top());
    el("home").onclick=()=>camera(()=>bridge.home());
    el("closer").onclick=()=>zoom(-140);
    el("farther").onclick=()=>zoom(140);
    el("open").onclick=browse;
    el("save").onclick=save;
    el("undo").onclick=()=>historyMove(false);
    el("redo").onclick=()=>historyMove(true);
    window.addEventListener("beforeunload",e=>{
      if (!log.dirty && !draft && !gesture) return;
      e.preventDefault();
      e.returnValue=true;
    });
    document.addEventListener("keydown",e=>{
      if (e.isComposing || sheet.open || e.altKey) return;
      const key=e.code, command=e.ctrlKey||e.metaKey;
      const editing=e.target instanceof HTMLInputElement || e.target instanceof HTMLSelectElement;
      if (key==="Escape") {
        if (gesture) cancelGesture();
        else if (draft) endDraft();
        else if (editing) e.target.blur();
        else if (!el("notice").hidden) el("notice").hidden=true;
        else hand(false);
        e.preventDefault();
        return;
      }
      if (command && (key==="KeyS" || key==="KeyO")) {
        e.preventDefault();
        if (!e.repeat) key==="KeyS" ? save() : browse();
        return;
      }
      if (editing && e.target.type!=="range") return;
      if (command) {
        if (key==="KeyZ" || key==="KeyY") {
          e.preventDefault();
          historyMove(key==="KeyY" || e.shiftKey);
        }
        return;
      }
      if (gesture) return;
      let run;
      if (key==="Space" && (pointer || !(e.target instanceof HTMLButtonElement))) {
        run=()=>{ space=true; mode(); preview(); };
      } else if (key==="F1") run=help;
      else if (key==="KeyH") run=()=>hand(true);
      else if (key==="KeyV") run=()=>hand(false);
      else if (key==="KeyR") run=()=>rotate(e.shiftKey?-1:1);
      else if (key==="KeyI") run=fold;
      else if (key==="KeyF") run=()=>camera(()=>bridge.home());
      else if (key==="KeyG") run=()=>camera(()=>bridge.top());
      else if (key==="BracketLeft" || key==="BracketRight") run=()=>adjust(key==="BracketLeft"?-1:1);
      else if (/^Digit[1-7]$/.test(key)) run=()=>choose(tools[Number(key.slice(-1))-1][0]);
      else if (key==="Backspace" && draft) run=popPoint;
      else if (key==="Enter" && draft && !(e.target instanceof HTMLButtonElement)) run=finish;
      if (run) {
        e.preventDefault();
        if (!e.repeat || key.startsWith("Bracket")) run();
      }
    });
    document.addEventListener("keyup",e=>{
      if (e.code==="Space" && space) {
        space=false;
        mode();
        preview();
      }
    });
    choose(group);
    present();
    updateScale();
    return {plan:log.plan};
  }
  if (typeof module==="object" && module.exports) module.exports={history,validate,validCommand,maxY};
  else root.StudioWorldUI={mount};
})(typeof window==="object" ? window : globalThis);

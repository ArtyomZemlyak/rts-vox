/* The renderer owns camera, picking and previews. Only accepted plans enter history. */
(function (root) {
  "use strict";
  const SCHEMA = "studio-world/1", LIMIT = 512, POINTS = 512;
  const names = {
    raise:"Поднять", lower:"Опустить", flatten:"Выровнять", smooth:"Сгладить", ridge:"Гребень",
    paint:"Покрытие", pond:"Пруд", river:"Река", grass:"Трава", forest:"Лес",
    place:"Установка", move:"Сдвиг", erase:"Ластик"
  };
  const families = {
    tree:"Деревья", rock:"Камни", bank:"Берега", wall:"Стены", plant:"Растения",
    building:"Здания", industry:"Промышленность", decoration:"Детали"
  };
  const tools = [
    ["kit","Элементы",["place"]], ["terrain","Рельеф",["raise","lower","flatten","smooth","ridge"]],
    ["paint","Грунт",["paint"]], ["water","Вода",["pond","river"]],
    ["grass","Трава",["grass"]], ["forest","Деревья",["forest","place"]], ["edit","Правка",["move","erase"]]
  ];
  const isEdit=k=>k==="move" || k==="erase";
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
    if (!c || typeof c.kind !== "string" || !has(names,c.kind) || isEdit(c.kind)) return false;
    const k = c.kind;
    if (k === "place" || k === "forest") {
      if (typeof c.model !== "string" || !has(p.models,c.model)) return false;
      if (k === "place") return keys(c,["kind","model","x","z","yaw","scale"])
        && inMap(p,c.x,c.z) && numeric(c.yaw,0,3) && numeric(c.scale,1,3);
      if (p.models[c.model].family !== "tree") return false;
    }
    const fields = ["kind","points","radius","strength","delta","level","material"];
    if (k === "forest") fields.push("model");
    if (["raise","lower","flatten","smooth","ridge"].includes(k) && c.edge === "soft") fields.push("edge");
    if (k === "ridge" && ["alpine","mesa"].includes(c.profile)) fields.push("profile");
    if (k === "river" && c.bank === "natural") fields.push("bank");
    return keys(c,fields) && Array.isArray(c.points)
      && numeric(c.points.length,k === "river" ? 2 : 1,POINTS)
      && c.points.every(pt => Array.isArray(pt) && pt.length === 2 && inMap(p,pt[0],pt[1]))
      && (k !== "river" || c.points.some(pt => !same(pt,c.points[0])))
      && numeric(c.radius,water(k)?p.cell:1,radiusMax(k)) && numeric(c.strength,k === "grass" ? 0 : 1,100)
      && numeric(c.delta,1,maxY(p)) && numeric(c.level,1,maxY(p))
      && Number.isSafeInteger(c.material) && p.materials.some(m => m.id === c.material);
  }
  function validate(plan,p) {
    if (plan?.schema==="studio-plan/1")
      throw Error("Это план мастерской. Откройте F1 → «План и сборка» → «Перенести из мастерской».");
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
    let now, saved, session=0;
    const past = [], future = [];
    function apply(next,check) {
      bridge.set(next,check);
      now = next;
    }
    function open(plan) {
      apply(validate(plan,project));
      ++session;
      saved = now;
      past.length = future.length = 0;
    }
    function commit(next,check) {
      const old = now;
      apply(next,check);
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
      get session(){ return session; },
      saved(commands=now,origin=session) {
        if (origin!==session) return false;
        saved=commands;
        return saved===now;
      },
      undo: () => move(past,future),
      redo: () => move(future,past),
      open,
      add(c) {
        if (now.length >= LIMIT) throw Error("Лимит действий исчерпан. Удалите ненужную правку.");
        if (!validCommand(c,project)) throw Error("Проверьте положение и параметры инструмента.");
        commit(now.concat(c));
      },
      transfer(group) {
        if (!group.commands.length || group.commands.some(c=>c.kind!=="place" || !validCommand(c,project)))
          throw Error("Проверьте положение и модели группы.");
        if (now.length+group.commands.length>LIMIT)
          throw Error("Свободных мест в плане осталось "+(LIMIT-now.length)+". Выберите отдельный предмет.");
        commit(now.concat(group.commands),group.check);
      },
      movePlace(i,x,z) {
        if (now[i]?.kind!=="place" || !inMap(project,x,z)) throw Error("Выберите место на карте.");
        if (now[i].x===x && now[i].z===z) return;
        const next=now.slice();
        next[i]={...now[i],x,z};
        commit(next);
      },
      remove(i) {
        if (!numeric(i,0,now.length-1)) throw Error("Выберите собственную правку на карте.");
        commit(now.slice(0,i).concat(now.slice(i+1)));
      }
    };
  }

  // Always use the tool and target captured on pointerdown. A drag that
  // returns to its starting point must never turn into an erase click.
  function finishEdit(log,g,hit,pt) {
    if (!hit || !isEdit(g.type)) return;
    if (g.dragged) {
      if (g.moving) log.movePlace(g.index,g.moving.x,g.moving.z);
    } else if (g.type==="erase" && dist(pt,g.at)<=6 && g.index===hit.index) {
      log.remove(hit.index);
    }
  }

  const PLAN_FILE="world-plan.json", BUILD_LIMIT=8*1024*1024;
  const planText=plan=>JSON.stringify(plan)+"\n";
  function downloadPlan(file) {
    const a=document.createElement("a");
    const url=URL.createObjectURL(file);
    try {
      a.href=url;
      a.download=PLAN_FILE;
      document.body.append(a);
      a.click();
    } finally {
      a.remove();
      setTimeout(()=>URL.revokeObjectURL(url),30000);
    }
  }
  async function writePlan(log,browser,download=downloadPlan) {
    const plan=log.plan(), origin=log.session;
    const file=new Blob([planText(plan)],{type:"application/json"});
    let handle;
    if (typeof browser.showSaveFilePicker==="function") {
      try {
        handle=await browser.showSaveFilePicker({
          suggestedName:PLAN_FILE,
          types:[{description:"План карты Studio",accept:{"application/json":[".json"]}}]
        });
      } catch (e) {
        if (e.name==="AbortError") return {state:"cancelled"};
        if (e.name!=="NotSupportedError" && e.name!=="SecurityError") throw e;
      }
    }
    if (!handle) {
      download(file);
      return {state:"download",size:file.size};
    }
    const stream=await handle.createWritable();
    try {
      await stream.write(file);
      await stream.close();
    } catch (e) {
      try { await stream.abort(); } catch (_) { /* already closed */ }
      throw e;
    }
    // This exact revision is on disk. A later edit must still be dirty.
    const current=log.saved(plan.commands,origin);
    return {state:current?"saved":"earlier",size:file.size};
  }

  function readPlan(log,p,raw) {
    let data;
    try { data=JSON.parse(raw.replace(/^\uFEFF/,"")); }
    catch { throw Error("Не удалось прочитать JSON. Проверьте формат файла."); }
    validate(data,p);
    // Match the actual downloaded text, including source and every command.
    // Comparing reserialized input could accept duplicate keys or lossy numbers.
    if (raw.replace(/^\uFEFF/,"").replace(/\r\n/g,"\n")===planText(log.plan())) {
      log.saved();
      return null;
    }
    return data;
  }

  // This choice belongs to the native build, never to the edit log.
  function tankStart(p,checkPad=()=>"") {
    const enabled=p.canSpawn===true && p.zoneCount===0;
    const inside=(x,z)=>numeric(x,32,p.size[0]-33) && numeric(z,32,p.size[2]-33);
    const original=enabled && Array.isArray(p.spawn) && p.spawn.length===2
      && p.spawn.every(v=>numeric(v,0,2147483647))
      ? p.spawn.slice() : undefined;
    // Undefined inherits the source. Null explicitly requests --no-spawn.
    let at=original?.slice();
    let picking=false;
    return {
      enabled,
      hasOriginal:!!original,
      get changed(){ return at!==original && !same(at,original); },
      get picking(){ return picking; },
      get at(){ return at; },
      get issue(){
        if (!at) return "";
        if (!inside(...at)) return "Исходный старт вне допустимой области. Перенесите танк или уберите его перед сборкой.";
        return checkPad(...at);
      },
      begin(){ picking=enabled; },
      cancel(){ picking=false; },
      clear(){ if (enabled) at=null; picking=false; },
      restore(){ at=original?.slice(); picking=false; },
      reason(q) {
        if (!q?.ground) return "Укажите открытый грунт без воды и объектов.";
        if (!inside(q.x,q.z)) return "Отступите от границы карты на 3,2 м или больше.";
        return checkPad(q.x,q.z);
      },
      accept(q) {
        if (!picking || this.reason(q)) return false;
        at=[q.x,q.z];
        picking=false;
        return true;
      },
      get options(){
        if (at===null) return " --no-spawn";
        return at && inside(...at) ? " --spawn "+at.join(" ") : "";
      }
    };
  }
  function needsUnloadWarning(log,tank,draft,gesture,profileChanged=false) {
    return !!(log.dirty || tank.changed || draft || gesture || profileChanged);
  }
  function coordinates(p,values) {
    if (values.some(v=>!v.trim())) return {error:"Заполните все координаты. Например, 92,7 м — это 927 дм."};
    const dm=[];
    for (const [i,value] of values.entries()) {
      const part=/^(\d+)(?:[.,](\d))?$/.exec(value.trim());
      if (!part) return {error:"Введите целые метры или одну цифру после запятой."};
      const n=Number(part[1])*10+Number(part[2]||0), limit=p.size[i%2===0?0:2];
      if (!numeric(n,0,limit-1)) return {error:"Координата "+(i%2===0?"X":"Z")+" должна быть от 0 до "+metres(limit-1)+" м."};
      dm.push(n);
    }
    return {dm};
  }
  function layoutExample(p,key) {
    if (!/^[a-z][a-z0-9_-]*$/.test(key) || !has(p.layoutExamples||{},key)) return null;
    const item=p.layoutExamples[key];
    return typeof item?.title==="string" && typeof item.raw==="string" ? item : null;
  }
  // The physical preview already includes this pass. Recreate the same grid
  // for both layout import and publication, even in the fallback template.
  function uplandOption(p) {
    const seed=p.upland?.seed;
    if (Number.isInteger(seed) && seed>=0 && seed<=4294967295) return " --upland "+seed;
    return p.uplandDisabled===true ? " --no-upland" : "";
  }
  function layoutCommand(p,values,objectsOnly=false,dirty=false,example="") {
    if (dirty) return {error:"Сохраните текущий план карты. Если файл скачан, подтвердите его через Ctrl + O."};
    const {dm,error}=coordinates(p,values);
    if (error) return {error};
    const template=typeof p.layoutSource!=="string" || !p.layoutSource.startsWith('--scene "');
    const source=template ? '--scene "scene.ron"' : p.layoutSource;
    const out=/^out\/world-layout(?:-next(?:-\d+)?)?\.json$/.test(p.layoutTarget) ? p.layoutTarget : "out/world-layout.json";
    if (example && !layoutExample(p,example))
      return {error:"Выберите доступный пример библиотеки."};
    const layout=example ? "data/asset-studio/library/"+example+".json" : "studio-plan.json";
    return {template,text:'python -B scripts/asset-studio.py world import-layout "'+layout+'" '+
      source+uplandOption(p)+' --plan "'+PLAN_FILE+'" --at '+dm.join(" ")+(objectsOnly ? " --objects-only" : "")+' --out "'+out+'"'};
  }
  function fordCommand(p,values) {
    const {dm,error}=coordinates(p,values);
    if (error) return {error};
    const [x,z,u,v]=dm;
    if (x===u && z===v) return {error:"Выберите разные точки на противоположных берегах."};
    const target=/^out\/map(?:-next(?:-\d+)?)?$/.test(p.mapTarget)?p.mapTarget:"out/map";
    const out=/^out\/ford-check(?:-next(?:-\d+)?)?$/.test(p.fordTarget)?p.fordTarget:"out/ford-check";
    return {text:'python scripts/asset-studio.py world ford "'+target+'" --from '+x+' '+z+' --to '+u+' '+v+' --out "'+out+'"'};
  }
  // An empty selection inherits the verified source. Keep both templates
  // on a closed list of CLI options, separate from the physical edit log.
  const mountainProfile=value=>value==="alpine" || value==="landscape" ? value : "";
  function buildCommand(p,tank=tankStart(p),profile=p.mountainPreset) {
    const example=p.buildExample;
    const options=uplandOption(p)+(mountainProfile(profile) ? " --mountains "+profile : "")+tank.options;
    if (typeof example==="string" && example.includes("__PLAN__"))
      return {text:example.replace("__PLAN__",PLAN_FILE)+options,template:false};
    return {text:'python scripts/asset-studio.py world build "world-plan.json" --scene "scene.ron" --out "out/map"'+options,template:true};
  }
  const normal=s=>s.toLocaleLowerCase("ru").replace(/ё/g,"е").replace(/,/g,".");
  function matches(key,m,term) {
    const text=normal([m.name,key,families[m.family]||""].join(" "));
    return normal(term.trim()).split(/\s+/).every(word=>text.includes(word));
  }
  const dims=(m,k=1,turn=0) => {
    const [x,y,z]=m.size;
    return (turn%2 ? [z,y,x] : [x,y,z]).map(v=>metres(v*k)).join(" × ")+" м";
  };
  function cardText(m) {
    const [base,suffix]=m.name.split(" · ",2);
    const h=metres(m.size[1])+" м", type=families[m.family]||"Элемент";
    // A short collection label and a long descriptive subtitle trade places.
    if (suffix && suffix.length>2*base.length && !/\d/.test(suffix))
      return [suffix[0].toLocaleUpperCase("ru")+suffix.slice(1),base+" · "+h];
    return [base,suffix || type+" · "+h];
  }
  function pathLength(points) {
    let length=0;
    for (let i=1;i<points.length;++i) length+=dist(points[i-1],points[i]);
    return length;
  }
  // Ideal parabolic trough with round ends. Bends, shore variation and
  // the packed water boxes on the final terrain change the real cost.
  const waterEstimate=(r,d,length)=>(Math.PI*r*r/2+4*r*length/3)*d/1000;
  const cubic=new Intl.NumberFormat("ru-RU",{maximumFractionDigits:3});
  const volume=n=>cubic.format(n)+" м³";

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
    let timer,resetNoticeCopy;
    function notify(message,error=false,command="") {
      clearTimeout(timer);
      resetNoticeCopy?.();
      el("message").textContent=String(message);
      el("downloadTools").hidden=el("command").hidden=!command;
      el("command").textContent=command;
      el("notice").classList.toggle("error",error);
      el("notice").hidden=false;
      if (!error) timer=setTimeout(() => { el("notice").hidden=true; },command ? 14000 : 5200);
    }
    function report(e) { notify(e?.message || String(e),true); }
    el("dismiss").onclick=() => { el("notice").hidden=true; };
    let log, saving=false, fileAction="План и сборка";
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
        radius:water(k)?Math.max(40,p.cell) : k==="forest"?160 : 120,
        strength:k==="forest"?36 : k==="grass"?70 : k==="smooth"?50 : 100,
        delta:Math.min(water(k)?7:10,maxY(p)),level:Math.max(1,Math.round(maxY(p)/2)),auto:true
      };
    }
    settings.river.natural=true;
    Object.assign(settings.ridge,{
      radius:clamp(13*p.cell,160,radiusMax("ridge")),delta:Math.min(140,maxY(p)),strength:65,profile:"alpine"
    });
    let group = model ? "kit" : "terrain", kind=model ? "place" : "raise";
    let scale=1,yaw=0,pan=false,space=false,busy=false;
    let pointer=null, gesture=null, hovered=null, draft=null;
    let request=0, pendingMove=null, tip="";
    const actions=el("tools"), props=el("properties"), library=el("library");
    const single = () => group==="forest" ? tree : model;
    const value = () => settings[kind];
    const label = () => kind==="place" ? p.models[single()]?.name || "Установка" :
      kind==="paint" ? p.materials.find(m=>m.id===material)?.name || names.paint : names[kind];
    let lastLevel=null;
    const showHint = s => write(el("hint"),s);
    const tank=tankStart(p,bridge.spawnIssue);
    const mountains=el("mountains"), preset=mountainProfile(p.mountainPreset);
    mountains.value=preset;
    mountains.options[0].textContent="Как на исходной карте · "+
      (p.mountains==="alpine" ? "альпийский хребет" : "продолжение склонов");
    if (p.hasHorizon===false) {
      mountains.disabled=true;
      write(el("mountainGuide"),"Длина карты по Z меньше 76,8 м. В этой съёмке нет внешнего рельефа. Для изменения поля используйте кисть «Гребень».");
    }
    if (p.uplandStats) {
      const s=p.uplandStats, guide=el("mountainGuide");
      write(guide,"На поле включено выветривание · зерно "+p.upland.seed+". "+
        (s.changed ? "Изменено узлов сетки "+s.changed+", углубление до "+metres(s.max_cut_dm)+" м. " :
         "На исходной сетке нет подходящих открытых склонов. ")+guide.textContent);
    }
    if (p.reliefView) {
      const guide=el("mountainGuide");
      const note=p.reliefView.missing==="checker"
        ? "Для показа скал и склонов за сеткой обновите asset-studio-check. Здесь видна только исходная сетка."
        : p.reliefView.missing ? "Для этой сетки доступно только редактируемое поле."
        : "Склоны вне сетки и на занятых участках показаны по пробам каждые "+metres(p.reliefView.pitch)+" м.";
      write(guide,note+" Опоры и воксельные столкновения проверяйте после сборки командой из шага 3. "+guide.textContent);
    }
    let previousPan=false, tankIssue="";
    const attached=() => !!draft || !!gesture || tank.picking;
    const modes = tools.map(([key,title],i)=>{
      const b=button(title+" · "+(i+1),()=>choose(key),key==="edit"?"move":key,title);
      b.disabled=(key==="kit" && !entries.length) || (key==="forest" && !trees.length)
        || (!p.materials.length && key!=="kit" && key!=="edit");
      actions.append(b);
      return b;
    });
    function present() {
      const editing=attached();
      el("undo").disabled=editing || !log.canUndo;
      el("redo").disabled=editing || !log.canRedo;
      el("save").disabled=el("open").disabled=editing || saving;
      el("export").disabled=busy || editing;
      el("pickTank").disabled=el("clearTank").disabled=el("restoreTank").disabled=busy || editing;
      el("dirty").hidden=!log.dirty;
      el("save").classList.toggle("pending",log.dirty);
      write(el("usage"),"Правки  "+log.current.length+" / "+LIMIT);
      write(el("fileStatus"),busy ? "Сборка…" : tankIssue ? "Проверьте старт" : log.dirty ? "Не сохранено" :
        mountains.value!==preset ? "Рельеф фона изменён" : tank.changed ? "Старт изменён" : fileAction);
      measurement();
      el("draft").hidden=!draft;
      if (draft) {
        const pts=draft.points;
        const length=pathLength(pts);
        write(el("length"),pts.length<2 ? "Укажите вторую точку" : "Река · "+pts.length+" т. · "+metres(length)+" м");
        el("finish").disabled=pts.length<2;
      }
    }
    function toolHint() {
      if (tank.picking) return "ЛКМ · старт танка на грунте　 Esc · отменить";
      if (pan || space) return "ЛКМ · перемещение карты";
      if (kind==="place") return (group==="forest" ? "ЛКМ · посадить" : "ЛКМ · установить")+"　 R · поворот　 [ ] · размер";
      if (kind==="move") return "Тяните предмет мышью　 E · ластик";
      if (kind==="erase") return "ЛКМ · удалить　 M · сдвиг";
      if (kind==="river") return draft ? "ЛКМ · добавить точку　 Enter · завершить　 Esc · отменить" : "Укажите начало реки на карте";
      return "ЛКМ · провести кистью　 [ ] · радиус　 Пробел · сдвиг";
    }
    function mode() {
      on(el("draw"),!pan);
      on(el("pan"),pan);
      canvas.classList.toggle("hand",pan||space);
      write(el("active"),tank.picking ? "Старт танка" : label());
      el("draw").title=tank.picking ? "Отменить выбор старта · Esc" : label()+" · правка карты · V";
      tip=toolHint();
      showHint(tip);
    }
    function choose(key,chosen) {
      if (gesture) return;
      if (draft) { notify("Завершите реку клавишей Enter или отмените её по Esc."); return; }
      const i=tools.findIndex(v=>v[0]===key);
      if (i<0 || modes[i].disabled) return;
      if (tank.picking) { tank.cancel(); present(); }
      if (el("workspace").classList.contains("folded")) fold();
      lastLevel=null;
      group=key;
      kind=chosen || (key==="edit" ? "move" : choices[key]) || tools[i][2][0];
      choices[key]=kind;
      pan=false;
      modes.forEach((b,j)=>on(b,j===i));
      el("title").textContent=tools[i][1];
      const switches=el("switches");
      switches.replaceChildren();
      switches.className=key;
      if (tools[i][2].length>1) for (const op of tools[i][2]) {
        const title=key==="forest" ? (op==="place" ? "Посадить" : "Лес") : names[op];
        const hint=isEdit(op) ? title+(op==="move" ? " · M" : " · E") : title;
        const b=button(hint,()=>choose(key,op),op==="place"?"tree":op,title);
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
    const cardTip=el("cardTip");
    let hoverDelay;
    function hideTip() {
      clearTimeout(hoverDelay);
      cardTip.hidden=true;
    }
    function cardHelp(button,m,paint) {
      button.removeAttribute("title"); // one tooltip for both keyboard and pointer
      function show() {
        hideTip();
        if (!button.isConnected || sheet.open) return;
        const rect=button.getBoundingClientRect();
        const panel=el("panel").getBoundingClientRect();
        write(cardTip.firstElementChild,m.name);
        write(cardTip.lastElementChild,paint ? "Покрытие грунта" : "X × Y × Z   ·   "+dims(m));
        cardTip.hidden=false;
        cardTip.style.left=Math.max(8,Math.min(panel.right+8,window.innerWidth-cardTip.offsetWidth-8))+"px";
        cardTip.style.top=clamp(rect.top,8,window.innerHeight-cardTip.offsetHeight-8)+"px";
      }
      button.onpointerenter=e=>{
        hideTip();
        if (e.pointerType!=="touch") hoverDelay=setTimeout(show,320);
      };
      button.onfocus=()=>{
        if(button.matches(":focus-visible")) requestAnimationFrame(()=>{
          if (button===document.activeElement && button.matches(":focus-visible")) show();
        });
      };
      button.onpointerleave=button.onblur=hideTip;
    }
    library.addEventListener("scroll",hideTip);
    el("panel").addEventListener("scroll",hideTip);
    window.addEventListener("resize",hideTip);
    window.addEventListener("blur",hideTip);
    el("compact").onclick=()=>{
      hideTip();
      const compact=library.classList.toggle("compact");
      on(el("compact"),compact);
      el("compact").title=compact?"Вернуть плитки":"Компактный список";
      library.querySelector('[aria-pressed="true"]')?.scrollIntoView({block:"nearest"});
    };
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
      hideTip();
      observer?.disconnect();
      library.replaceChildren();
      const paint=kind==="paint";
      const show=group==="kit" || group==="forest" || paint;
      library.hidden=el("compact").hidden=el("count").hidden=!show;
      if (!show) return;
      const term=search.value.trim();
      const rows=paint ? p.materials.map(m=>[m.id,m]) : group==="forest" ? trees :
        entries.filter(([key,m])=>(!family.value || m.family===family.value) &&
          (!term || matches(key,m,term)));
      const filtered=group==="kit" && (term || family.value);
      write(el("count"),rows.length+(filtered ? " / "+entries.length : ""));
      if (!rows.length) {
        const reset=button("Очистить фильтры",()=>{
          search.value=family.value="";
          fillLibrary();
          search.focus();
        },null,"Очистить фильтры");
        reset.className="edge";
        library.append(make("p","","Нет совпадений"),reset);
      }
      const list=document.createDocumentFragment();
      for (const [key,m] of rows) {
        const caption=paint ? m.name : m.name+" · "+dims(m);
        const b=button(caption,()=>{
          hideTip();
          if (gesture) return;
          if (tank.picking) { tank.cancel(); present(); }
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
        const [title,detail]=paint ? [m.name] : cardText(m);
        b.append(pic,make("span","label",title));
        if (detail) b.append(make("small","",detail));
        cardHelp(b,m,paint);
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
        measurement();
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
      summary(m.name,"X × Y × Z · "+dims(m,scale,yaw));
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
    function measurement() {
      if (!adjustable(kind)) return;
      const opt=value(), c=gesture?.command;
      const level=opt.auto ? draft?.first ?? c?.level ?? lastLevel : opt.level;
      const wet=water(kind);
      let text=level==null ? "Укажите высоту первым щелчком" :
        (wet?"Вода":"Площадка")+" · Y "+metres(level)+" м";
      if (wet && level!=null) text+=" · дно "+metres(level-opt.delta)+" м";
      const warning=wet && level!=null && (level<=opt.delta || level>p.size[1]-3);
      const result=el("levelGuide");
      result.classList.toggle("warn",warning);
      write(result,text);
      if (wet) {
        const length=pathLength(draft?.points ?? c?.points ?? []);
        const estimate=waterEstimate(opt.radius,opt.delta,length);
        const width="Ширина ≈ "+metres(opt.radius*2)+" м";
        write(el("estimate"),width+" · ≈ "+volume(estimate));
        const issue=el("levelWarning");
        const message=p.interpolated===false ? "Для воды нужна непрерывная поверхность." :
          warning ? "Дно должно быть выше нуля. Оставьте 0,2 м для берега сверху." :
          estimate>p.waterBudget/1000 ? "Оценка выше исходного лимита воды." : "";
        issue.hidden=!message;
        write(issue,message);
      }
    }
    function properties() {
      props.replaceChildren();
      if (kind==="place") { placement(); return; }
      if (isEdit(kind)) {
        if (kind==="move")
          summary("Сдвиг · M","Перетащите предмет левой кнопкой мыши. Щелчок ничего не меняет. Esc отменяет перетаскивание.");
        else
          summary("Ластик · E","Щелчок удаляет предмет или весь мазок. Чтобы сдвинуть предмет без риска удаления, нажмите M.");
        const target=make("p","","Наведите курсор на объект карты");
        target.id="editTarget";
        props.append(target);
        return;
      }
      if (kind==="forest") summary(p.models[tree].name,"Кисть леса");
      if (kind==="paint") props.append(make("h3","",label()));
      metric("radius","Радиус",water(kind)?p.cell:1,radiusMax(kind),"м");
      if (kind==="raise" || kind==="lower" || kind==="ridge" || water(kind)) {
        metric("delta",water(kind) ? "Глубина" : kind==="ridge" ? "Подъём" : "Шаг высоты",1,maxY(p),"м");
      }
      if (kind==="river") {
        const mode=make("input"), field=make("label","check");
        mode.type="checkbox";
        mode.checked=!!value().natural;
        mode.onchange=()=>{ value().natural=mode.checked; properties(); preview(); };
        field.title="Изгибы дают отмели и обрывы. Оставьте место для расширения до 1,65 радиуса.";
        field.append(mode,document.createTextNode("Естественные берега"));
        props.append(field);
      }
      if (!water(kind)) {
        const density=kind==="forest" || kind==="grass";
        metric("strength",density?"Плотность":kind==="ridge"?"Эрозия":"Сила",kind==="grass"?0:1,100,"%");
      }
      if (adjustable(kind)) {
        const auto=make("input"), field=make("label","check");
        auto.type="checkbox";
        auto.checked=value().auto;
        auto.onchange=()=>{
          value().auto=auto.checked;
          if (!auto.checked) value().level=draft?.first ?? lastLevel ?? value().level;
          properties();
          preview();
        };
        field.append(auto,document.createTextNode("Высота по первому клику"));
        props.append(field);
        if (!auto.checked) metric("level",water(kind) ? "Уровень воды" : "Высота Y",1,maxY(p),"м");
        const measure=make("div","levels"), result=make("span");
        result.id="levelGuide";
        measure.append(result);
        if (water(kind)) {
          const estimate=make("span"), warning=make("span","warn");
          estimate.id="estimate";
          warning.id="levelWarning";
          estimate.title="Приближённый объём одного мазка. Фактический объём зависит от берегов и рельефа.";
          const paint=p.materials.find(m=>m.id===material);
          const layer=kind==="river"&&value().natural?"Дно":"Берег";
          measure.append(estimate,warning,make("span","",layer+" · "+paint.name));
        }
        props.append(measure);
        measurement();
        const tip=kind==="river" ? "Щелчками проложите русло. Enter завершает, Backspace убирает точку." :
          kind==="pond" ? "Щёлкните для пруда или протяните кисть. Грунт берега выберите в «Грунт»." :
          "Сила 100 % задаёт ровную площадку. Снимите флажок для ввода Y в метрах.";
        const guide=button("Рельеф и вода · F1",()=>help("riverGuide"),null,"Подробнее · F1");
        guide.className="guide";
        props.append(make("p","",tip),guide);
      }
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
      if (kind==="ridge") {
        const menu=make("select"), field=make("label","check");
        for (const [id,name] of [["alpine","Острые пики"],["mesa","Столовые горы"],["","Скальный гребень"]]) {
          const option=make("option","",name);
          option.value=id;
          menu.append(option);
        }
        menu.value=value().profile;
        menu.onchange=()=>{ value().profile=menu.value; preview(); };
        field.append(document.createTextNode("Профиль"),menu);
        props.append(field,make("p","","Щёлкните для утёса или проведите линию хребта. Эрозия добавляет ложбины и осыпи."));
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
      if (gesture || isEdit(kind)) return;
      if (kind==="place") { resize(scale+direction); return; }
      const opt=value(), step=Math.max(1,Math.round(opt.radius*0.1));
      opt.radius=clamp(opt.radius+direction*step,water(kind)?p.cell:1,radiusMax(kind));
      properties();
      preview();
    }

    function pick(pt) {
      if (!pt || pt[0]<0 || pt[1]<0 || pt[0]>=canvas.clientWidth || pt[1]>=canvas.clientHeight) return null;
      const q=bridge.pick(pt[0],pt[1]);
      if (!q || ![q.x,q.y,q.z].every(Number.isFinite)) return null;
      const x=Math.round(q.x), z=Math.round(q.z);
      if (!inMap(p,x,z)) return null;
      return {x,y:Math.round(q.y),z,index:q.index,ground:q.ground===true};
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
      if (kind==="ridge") {
        c.material=6;
        if (value().profile) c.profile=value().profile;
      }
      if (kind==="river" && value().natural) c.bank="natural";
      if (["raise","lower","flatten","smooth","ridge"].includes(kind)) c.edge="soft";
      return c;
    }
    function preview() {
      let reason="";
      const q=hovered;
      canvas.classList.toggle("movable",kind==="move" && !tank.picking && log.current[q?.index]?.kind==="place");
      if (pan || space || (gesture && gesture.type==="nav")) {
        bridge.cursor(null);
      } else if (tank.picking) {
        reason=q ? tank.reason(q) : "";
        bridge.cursor(q && !reason ? {kind:"spawn",radius:20,points:[coord(q)]} : null);
      } else if (draft) {
        const points=draft.points.slice();
        if (q && points.length<POINTS && !same(coord(q),points[points.length-1])) points.push(coord(q));
        bridge.cursor(stroke(draft.first,points));
      } else if (isEdit(gesture?.type) && gesture.moving) {
        reason=bridge.cursor({...gesture.moving,moving:gesture.index});
      } else if (!q || isEdit(kind)) {
        bridge.cursor(null);
      } else if (kind==="place") {
        reason=bridge.cursor(place(q));
      } else if (gesture?.type==="stroke") {
        bridge.cursor({...gesture.command,points:gesture.command.points.slice()});
      } else {
        bridge.cursor(stroke(level(q),[coord(q)]));
      }
      const status=el("siteMessage");
      write(status,reason || "");
      status.hidden=!reason;
    }
    function locate(q) {
      hovered=q;
      if (!tank.picking && adjustable(kind)) {
        if (q && !draft && !gesture && !pan && !space && value().auto) lastLevel=level(q);
        measurement();
      }
      const coords=q ? "X "+metres(q.x)+"　 Z "+metres(q.z)+"　 Y "+metres(q.y)+" м" : "X —　 Z —　 Y —";
      write(el("coords"),coords);
      if (!tank.picking && isEdit(kind)) {
        const index=isEdit(gesture?.type) ? gesture.index : q?.index;
        const c=numeric(index,0,log.current.length-1) && log.current[index];
        const what=c && ("№"+(index+1)+" · "+(c.model?p.models[c.model].name:names[c.kind]));
        const fixed=kind==="move" && c && c.kind!=="place";
        write(el("editTarget"),fixed ? "Мазок нельзя передвинуть" : what || "Наведите курсор на объект карты");
        const action=kind==="move" || gesture?.dragged ? "Тяните " : "Удалить ";
        showHint(what && !pan && !space ? (fixed ? "Выберите отдельный предмет" : action+what) : tip);
      }
    }
    function change(fn) {
      try {
        fn();
        el("notice").hidden=true;
        if (tank.at) {
          const previous=tankIssue;
          updateBuild();
          if (tankIssue && previous!==tankIssue) notify("Старт танка · "+tankIssue+" Откройте «План и сборка».",true);
        }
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
      if (gesture || tank.picking) return;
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
      hideTip();
      const folded=el("workspace").classList.toggle("folded");
      el("fold").setAttribute("aria-expanded",String(!folded));
      const name=folded?"Показать настройки":"Скрыть настройки";
      el("fold").setAttribute("aria-label",name);
      el("fold").title=name+" · I";
      requestAnimationFrame(refreshCamera);
    }
    function hand(v) {
      if (gesture) return;
      if (tank.picking) { tank.cancel(); present(); }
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
      if (isEdit(g?.type) && (g.dragged || dist(pt,g.at)>6)) {
        g.dragged=true;
        const old=log.current[g.index];
        if (old?.kind==="place") {
          canvas.classList.add("dragging");
          const [dx,dz]=bridge.dragOffset(g.at,pt);
          g.moving=hit ? {...old,x:old.x+dx,z:old.z+dz} : null;
        }
      }
      if (hit && g?.type==="stroke") appendStroke(g,hit,final);
      locate(hit);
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
        if (tank.picking) {
          if (tank.reason(q)) { preview(); return; }
          gesture={id,type:"spawn",at:pt};
        } else if (isEdit(kind) && (!numeric(q.index,0,log.current.length-1) ||
                   (kind==="move" && log.current[q.index].kind!=="place"))) {
          preview();
          return;
        } else if (kind==="place" || isEdit(kind) || kind==="river") {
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
      // An excursion and return within a single animation frame is a drag.
      if (isEdit(gesture?.type) && dist(pendingMove,gesture.at)>6) gesture.dragged=true;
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
      if (g.type==="spawn") {
        if (dist(pt,g.at)<=6 && tank.accept(hit)) finishTank();
        return;
      }
      if (g.type==="stroke") change(()=>log.add(g.command));
      else if (hit && g.type==="place") change(()=>log.add(place(hit)));
      else if (hit && g.type==="river") addPoint(hit);
      else if (isEdit(g.type) && (g.moving || g.type==="erase")) {
        change(()=>finishEdit(log,g,hit,pt));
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

    let cli, resetBuildCopy;
    function updateBuild() {
      resetBuildCopy?.();
      resetNoticeCopy?.();
      write(el("tankFeedback"),"");
      cli=buildCommand(p,tank,mountains.value);
      if (!el("command").hidden) el("command").textContent=cli.text;
      el("buildCode").textContent=cli.text;
      if (!tank.enabled) return;
      el("tankGuide").hidden=false;
      const at=tank.at;
      tankIssue=tank.issue;
      el("tankWarning").hidden=!tankIssue;
      write(el("tankWarning"),tankIssue);
      write(el("tankStatus"),at ? "Старт · X "+metres(at[0])+" м · Z "+metres(at[1])+" м" :
        at===null ? "Танк убран" : "Без танка");
      write(el("pickTank"),at ? "Перенести старт" : "Выбрать старт танка");
      el("clearTank").hidden=!at;
      el("restoreTank").hidden=!tank.changed;
      write(el("restoreTank"),tank.hasOriginal ? "Вернуть старт карты" : "Сбросить параметр старта");
      el("restoreTank").title=tank.hasOriginal ? "Восстановить исходные координаты танка" :
        "Вернуть исходную команду без --spawn и --no-spawn";
    }
    function finishTank() {
      pan=previousPan;
      cancelGesture();
      updateBuild();
      mode();
      present();
      help("filesGuide");
      el("pickTank").focus();
    }
    mountains.onchange=()=>{
      updateBuild();
      present();
    };
    updateBuild();
    if (!cli.template && typeof p.verifyExample==="string" && p.verifyExample.trim())
      el("verifyCode").textContent=p.verifyExample;
    el("sourceGuide").textContent=cli.template ?
      "Это пример. Замените scene.ron путём к исходной сцене. Если при открытии задавали --owners или --base, добавьте те же параметры с путями." :
      "Команда учитывает источник этого проекта. Если загрузка получила другое имя, замените world-plan.json.";
    const budgets=[];
    if (Number.isSafeInteger(p.waterBudget)) budgets.push("вода "+volume(p.waterBudget/1000));
    if (Number.isSafeInteger(p.blockBudget)) budgets.push("блоки "+p.blockBudget.toLocaleString("ru-RU"));
    const capacity=budgets.length ? "Исходный запас карты · "+budgets.join(" · ")+". " : "";
    el("budgetGuide").textContent=capacity+"Сборщик принимает JSON до 8 МиБ и до "+LIMIT+" правок.";
    el("waterGuide").textContent=capacity+"Объём на панели оценивает одно русло без учёта изгибов и рельефа. Расчёт при завершении учитывает все правки. Материал берега задаёт выбор в разделе «Грунт».";
    function locked() {
      if (!attached()) return false;
      notify(tank.picking ? "Укажите старт или нажмите Esc." : draft ? "Завершите реку по Enter или сбросьте по Esc." : "Завершите жест на карте.");
      return true;
    }
    let ticket=0;
    async function save() {
      if (saving || locked()) return;
      ++ticket; // Supersede a pending file.text() from an earlier Ctrl+O.
      saving=true;
      present();
      try {
        const result=await writePlan(log,window);
        if (result.state==="cancelled") {
          notify("Сохранение отменено.");
          return;
        }
        if (result.state==="earlier") {
          notify("Сохранена предыдущая версия. В плане уже есть другие правки. Сохраните их отдельно.");
          return;
        }
        const linked=result.state==="download";
        const status=linked ? "Загрузка запрошена. Проверьте имя файла и откройте его через Ctrl + O, чтобы подтвердить сохранение." :
          "План записан.";
        fileAction=linked ? "Проверьте загрузку" : "План сохранён";
        const large=result.size>BUILD_LIMIT;
        const size=Math.ceil(result.size/1024).toLocaleString("ru-RU")+" КиБ";
        const note=large ? "Для сборки сократите план до 8 МиБ." :
          cli.template ? "В примере замените scene.ron и добавьте --owners или --base, если задавали их." :
          "Сборка из корня проекта";
        if (tankIssue) {
          notify(status+" "+tankIssue+" Проверьте «План и сборка»."+(large ? " "+note : ""),true);
          return;
        }
        const tankNote=tank.options ? "Параметр танка есть только в команде сборки. " : "";
        const terrainNote=mountains.value ? "Дальний рельеф задан командой сборки. " : "";
        notify(status+" "+size+". "+tankNote+terrainNote+"В команде проверьте путь и имя "+PLAN_FILE+". "+note,
               large,cli.text);
      } catch(e) { report(e); }
      finally { saving=false; present(); }
    }
    function browse() {
      if (!saving && !locked()) el("file").click();
    }
    el("file").onchange=async e=>{
      const file=e.target.files[0];
      e.target.value="";
      if (!file || saving) return;
      const id=++ticket;
      try {
        if (file.size>16*1024*1024) throw Error("Для открытия нужен JSON до 16 МиБ. Сборщик принимает до 8 МиБ.");
        const raw=await file.text();
        if (ticket!==id || attached()) return;
        const data=readPlan(log,p,raw);
        if (data===null) {
          fileAction="План сохранён";
          present();
          notify("Файл совпадает с текущим планом. История правок сохранена.");
          return;
        }
        if (log.dirty || log.canUndo || log.canRedo) {
          const warning=log.dirty ? "Заменить несохранённые правки загружаемым планом?" :
            "Открыть другой план? История отмены текущего плана очистится.";
          if (!window.confirm(warning)) return;
        }
        if (change(()=>log.open(data))) {
          fileAction="План открыт";
          present();
          const large=file.size>BUILD_LIMIT;
          const note=tankIssue ? " Старт танка · "+tankIssue : tank.options ? " Параметр танка в команде сборки оставлен без изменения." : "";
          const pathNote=file.name===PLAN_FILE ? "" : ". В команде сборки замените "+PLAN_FILE+" путём к открытому файлу.";
          notify("План открыт · "+file.name+pathNote+note+(large ? ". Сборщик принимает JSON до 8 МиБ. Скачайте компактный план и проверьте размер." : ""),large);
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
    const chapters=Array.from(el("chapters").querySelectorAll("button"));
    function help(page="keysGuide") {
      if (gesture) return;
      if (tank.picking) {
        tank.cancel();
        pan=previousPan;
        cancelGesture();
        mode();
        present();
        page="filesGuide";
      }
      hideTip();
      for (const b of chapters) {
        const id=b.getAttribute("aria-controls");
        el(id).hidden=page!==id;
        on(b,page===id);
      }
      if (page==="filesGuide") updateLayout();
      if (!sheet.open) sheet.showModal();
      sheet.scrollTop=0;
    }
    for (const b of chapters) b.onclick=()=>help(b.getAttribute("aria-controls"));
    el("pickTank").onclick=()=>{
      if (!tank.enabled || attached() || busy) return;
      sheet.close();
      el("notice").hidden=true;
      tank.begin();
      previousPan=pan;
      space=pan=false;
      cancelGesture();
      mode();
      present();
      canvas.focus({preventScroll:true});
    };
    function reviseTank(restore) {
      if (!tank.enabled || attached() || busy) return;
      if (restore) tank.restore();
      else tank.clear();
      el("notice").hidden=true;
      updateBuild();
      if (restore) {
        const result=tank.hasOriginal ? "Исходный старт восстановлен." : "Восстановлен исходный вариант без старта.";
        write(el("tankFeedback"),result+(tankIssue ? "" : " Скопируйте обновлённую команду."));
      }
      present();
      el("pickTank").focus();
    }
    el("clearTank").onclick=()=>reviseTank(false);
    el("restoreTank").onclick=()=>reviseTank(true);
    function copy(id,output) {
      const b=el(id), node=el(output);
      const text=b.lastChild, caption=text.nodeValue;
      let reset,version=0;
      b.onclick=async()=>{
        const command=node.textContent, request=++version;
        try {
          await navigator.clipboard.writeText(command);
          if (request!==version || node.textContent!==command) return;
          text.nodeValue="Скопировано";
          if (id==="copyBuild") write(el("tankFeedback"),"");
        } catch (_) {
          if (request!==version || node.textContent!==command) return;
          // Local HTML may have no Clipboard API. Keep a selectable command.
          const range=document.createRange(), selected=window.getSelection();
          range.selectNodeContents(node);
          selected.removeAllRanges();
          selected.addRange(range);
          text.nodeValue="Нажмите Ctrl + C";
        }
        clearTimeout(reset);
        reset=setTimeout(()=>{text.nodeValue=caption;},2400);
      };
      return ()=>{ version++; clearTimeout(reset); text.nodeValue=caption; };
    }
    resetNoticeCopy=copy("copyNotice","command");
    resetBuildCopy=copy("copyBuild","buildCode");
    copy("copyVerify","verifyCode");
    const resetLayoutCopy=copy("copyLayout","layoutCode");
    const layoutFields=[el("layoutX"),el("layoutZ")], objectsOnly=el("objectsOnly");
    const picker=el("layoutFile"), selection=el("layoutItem"), placeLayout=el("placeLayout");
    const transferStatus=el("transferStatus"), examples=el("layoutExample");
    for (const key of Object.keys(p.layoutExamples||{})) {
      const item=layoutExample(p,key);
      if (item) examples.append(new Option(item.title,key));
    }
    examples.hidden=examples.options.length===1;
    examples.value="";
    let sourceLayout=null, layoutTicket=0, reading=false, readError="";
    function updateLayout() {
      resetLayoutCopy();
      const values=layoutFields.map(field=>field.value);
      const issue=attached() || saving || busy ? "Завершите текущую правку или сохранение." : "";
      const cmd=issue ? {error:issue} : layoutCommand(p,values,objectsOnly.checked,log.dirty,examples.value);
      const missing=sourceLayout?.omitted.length && !objectsOnly.checked;
      const reason=issue || readError || (reading ? "Проверяем план мастерской…" :
        !sourceLayout ? (examples.hidden ? "Выберите файл мастерской." : "Выберите пример или свой studio-plan.json.") :
        missing ? "Подтвердите пропуск игровых объектов." : coordinates(p,values).error);
      placeLayout.disabled=!!reason;
      transferStatus.textContent=reason || "После переноса сохраните план карты через Ctrl + S.";
      el("layoutFeedback").textContent=cmd.error || (cmd.template ?
        "В образце замените scene.ron и добавьте исходные --owners или --base, если задавали их." :
        "Проверьте имена обоих файлов и выберите свободное имя после --out.");
      el("layoutCode").textContent=cmd.text||"";
      el("layoutCode").hidden=el("copyLayout").disabled=!cmd.text;
    }
    for (const field of [...layoutFields,objectsOnly]) field.addEventListener("input",updateLayout);
    el("chooseLayout").onclick=()=>picker.click();
    picker.onchange=()=>{
      const file=picker.files[0];
      picker.value="";
      if (!file) return;
      examples.value="";
      return loadLayout(file.name,()=>{
        if (file.size>512*1024) throw Error("План мастерской превышает 512 КиБ. Используйте перенос через терминал.");
        return file.text();
      });
    };
    examples.onchange=()=>{
      const item=layoutExample(p,examples.value);
      return loadLayout("",item ? ()=>item.raw : null);
    };
    async function loadLayout(name,readText) {
      const version=++layoutTicket;
      readError="";
      reading=!!readText;
      sourceLayout=null;
      objectsOnly.checked=false;
      selection.hidden=true;
      selection.replaceChildren();
      el("layoutName").textContent=name;
      updateLayout();
      if (!readText) return;
      try {
        const raw=await readText();
        if (version!==layoutTicket || !sheet.open) return;
        const source=await root.StudioTransfer.read(p,raw);
        if (version!==layoutTicket || !sheet.open) return;
        sourceLayout=source;
        selection.append(new Option("Все предметы · "+source.objects.length,"-1"));
        source.objects.forEach((item,i)=>selection.append(new Option(item.label,String(i))));
        selection.hidden=source.objects.length===1;
        if (source.omitted.length) el("layoutName").textContent=(name ? name+" · " : "")+"Пропуск по согласию: "+source.omitted.join(", ");
        reading=false;
        updateLayout();
      } catch(e) {
        if (version!==layoutTicket) return;
        sourceLayout=null;
        reading=false;
        readError=e.message;
        updateLayout();
      }
    }
    selection.onchange=updateLayout;
    placeLayout.onclick=()=>{
      if (placeLayout.disabled || !sourceLayout || attached() || saving || busy) return;
      ++ticket; // Supersede an earlier Ctrl+O read before appending to this session.
      let group;
      try {
        const point=coordinates(p,layoutFields.map(field=>field.value));
        if (point.error) throw Error(point.error);
        group=root.StudioTransfer.prepare(p,sourceLayout,point.dm,Number(selection.value),objectsOnly.checked);
        log.transfer(group);
      } catch(e) {
        transferStatus.textContent="Перенос отменён. "+e.message;
        return;
      }
      const skipped=sourceLayout.omitted.length;
      sheet.close();
      clearPending();
      pointer=null;
      locate(null);
      choose("edit","move");
      updateBuild();
      present();
      camera(()=>bridge.showGroup(group.focus));
      canvas.focus({preventScroll:true});
      notify("Перенесено: "+group.commands.length+(skipped ? ". Пропущено: "+skipped : "")+
        ". Сдвиг включён. Тяните предмет мышью. Ctrl + Z отменит весь перенос."+
        (tankIssue ? " Старт танка · "+tankIssue : ""),!!tankIssue);
    };
    function resetLayout() {
      ++layoutTicket;
      readError="";
      if (!sourceLayout) {
        examples.value="";
        el("layoutName").textContent="";
      }
      reading=false;
      objectsOnly.checked=false;
      updateLayout();
    }
    el("layoutGuide").addEventListener("toggle",e=>{ if (!e.target.open) resetLayout(); });
    sheet.addEventListener("close",resetLayout);
    const resetFordCopy=copy("copyFord","fordCode");
    const fordFields=[el("fordX"),el("fordZ"),el("fordEndX"),el("fordEndZ")];
    function updateFord() {
      resetFordCopy();
      const cmd=fordCommand(p,fordFields.map(field=>field.value));
      el("fordFeedback").textContent=cmd.error||"Команда готова. Обе машины получат один и тот же маршрут.";
      el("fordCode").textContent=cmd.text||"";
      el("fordCode").hidden=el("copyFord").disabled=!cmd.text;
    }
    for (const field of fordFields) field.addEventListener("input",updateFord);
    updateFord();
    el("fileStatus").onclick=el("buildGuide").onclick=()=>help("filesGuide");
    el("help").onclick=()=>help();
    el("closeHelp").onclick=()=>sheet.close();
    el("finish").onclick=finish;
    el("cancel").onclick=endDraft;
    el("back").onclick=popPoint;
    el("fold").onclick=fold;
    function switchZones() {
      const visible=el("zones").getAttribute("aria-pressed")!=="true";
      on(el("zones"),visible);
      bridge.protectedAreas(visible);
    }
    el("zones").onclick=switchZones;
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
      if (!needsUnloadWarning(log,tank,draft,gesture,mountains.value!==preset)) return;
      e.preventDefault();
      e.returnValue=true;
    });
    document.addEventListener("keydown",e=>{
      if (e.isComposing || sheet.open || e.altKey) return;
      const key=e.code, command=e.ctrlKey||e.metaKey;
      const editing=e.target instanceof HTMLInputElement || e.target instanceof HTMLSelectElement;
      if (key==="F1" && !command) {
        e.preventDefault();
        if (!e.repeat) help(adjustable(kind)?"riverGuide":"keysGuide");
        return;
      }
      if (key==="Escape") {
        hideTip();
        if (tank.picking) { tank.cancel(); finishTank(); }
        else if (gesture) cancelGesture();
        else if (draft) endDraft();
        else if (e.target===search && search.value) { search.value=""; fillLibrary(); }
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
      } else if (key==="Slash" && entries.length) run=()=>{
        choose("kit");
        if (!draft) { search.focus(); search.select(); }
      };
      else if (key==="KeyM") run=()=>choose("edit","move");
      else if (key==="KeyE") run=()=>choose("edit","erase");
      else if (key==="KeyH") run=()=>hand(true);
      else if (key==="KeyV") run=()=>hand(false);
      else if (key==="KeyR") run=()=>rotate(e.shiftKey?-1:1);
      else if (key==="KeyI") run=fold;
      else if (key==="KeyF") run=()=>camera(()=>bridge.home());
      else if (key==="KeyG") run=()=>camera(()=>bridge.top());
      else if (key==="KeyL") run=switchZones;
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
  if (typeof module==="object" && module.exports) module.exports={history,finishEdit,writePlan,readPlan,validate,validCommand,maxY,buildCommand,layoutCommand,fordCommand,tankStart,needsUnloadWarning,cardText,matches,dims,waterEstimate,pathLength};
  else root.StudioWorldUI={mount};
})(typeof window==="object" ? window : globalThis);

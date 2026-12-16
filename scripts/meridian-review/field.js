"use strict";

(() => {
  const $ = id => document.getElementById(id);
  const fmt = n => new Intl.NumberFormat("ru-RU").format(n);
  const pressed = (attr, key) => document.querySelectorAll("[data-"+attr+"]").forEach(button =>
    button.setAttribute("aria-pressed", String(button.dataset[attr] === String(key))));
  const titles = {still:"Целиком", move:"Движение", hit:"Попадание", break:"Разрушение", rest:"Остов"};
  const detail = {
    iris:{
      type:"Четырёхопорная платформа",
      cmd:["14-Iris","14-Iris","15-IrisLeg","16-IrisWreck","16-IrisWreck"],
      still:"Проведите границей сравнения через кольцо наверху. За форму обода отвечает модель, а просвет в центре есть и в физике.",
      move:"У каждой ноги по три звена. Ячейки поворачиваются вокруг креплений вместе с деталями корпуса.",
      hit:"Удар по ближней голени.",
      break:"Машина поворачивает в момент разрушения. Уцелевшие части ног отделяются в позе последнего шага.",
      cavity:"Снимите верх корпуса. Под кольцом видны узел опоры и пустые карманы вокруг него."
    },
    fumarole:{
      type:"Сочленённая гусеничная платформа",
      cmd:["17-Fumarole","17-Fumarole","18-FumaroleTrack","19-FumaroleWreck","19-FumaroleWreck"],
      still:"Два корпуса соединены шарниром. На каждом установлены две тележки. Просветы под бортами сохранены в физике.",
      move:"Передняя секция входит в поворот, а задняя меняет угол вокруг шарнира. Гусеницы закреплены на своих секциях.",
      hit:"Удар по задней тележке у земли.",
      break:"Передний корпус раскрывается над гусеницами. Задняя секция остаётся узнаваемой после разрыва сцепки.",
      cavity:"На срезе проследите за просветом между секциями и свободным местом под верхней крышкой."
    },
    meridian:{
      type:"Колёсный исследовательский ровер",
      cmd:["01-Meridian","25-RollStart","03-Rim","27-RollingWreck","27-RollingWreck"],
      still:"Зазоры между спицами видны в обоих режимах. Две арки принадлежат корпусу. Колёса вращаются независимо от него.",
      move:"На нулевом такте выемка внизу переднего колеса. Перейдите к шестому такту. Тот же участок поднялся на 2,60 м.",
      hit:"Луч входит в переднее колесо на высоте 20 см. Из обода выбито 94 ячейки. Выберите верхний удар для сравнения.",
      break:"Ровер разрушается на ходу. У обломков остаются форма, материал и координаты тех частей машины, из которых они получились.",
      low:"Точка попадания в 20 см от земли. Потеряно 94 из 438 ячеек колеса. Средняя высота их центров до удара — 57,4 см.",
      high:"Та же сторона и сила, точка попадания в 2,60 м от земли. Потеряно 78 ячеек колеса. Средняя высота их центров — 2,42 м.",
      dent:"От нижней кромки переднего колеса отделились десять ячеек. Сравните с кадром через шесть тактов.",
      roll:"Скол теперь сверху. Отделившийся кусок остался на земле у заднего колеса. Его координаты записаны в таблице edge.csv.",
      cavity:"Приблизьте арку и отсеки под настилом. В отдельном просмотрщике можно осмотреть колесо на сетке 10 и 20 см."
    }
  };
  const wheelCmd = {low:"21-LowerCells",high:"22-UpperCells",dent:"25-RollStart",roll:"26-RollSixTicks"};
  const info = FIELD.rigs;
  const built = Object.keys(titles);
  let rig = "iris", stage = "still", ready = false;
  const media = "media/field/";
  const canvas = $("pair"), ctx = canvas.getContext("2d", {alpha:false});
  let image = null, clip = null, drawing = null, elapsed = 0, speed = 1;
  let requestNo = 0, ticker = 0;
  const fps = FIELD.fps;
  const toFrame = t => Math.max(0, Math.min(Number($("time").max), Math.floor(t * fps + .0005)));
  function syncPlay() {
    const running = !!clip && !clip.paused && !clip.ended;
    $("play").textContent = running ? "Ⅱ" : "▶";
    $("play").setAttribute("aria-label", running ? "Пауза" : "Смотреть");
  }
  function frame() {
    if (!ready || !drawing) return;
    const source = drawing, w = canvas.width, h = canvas.height;
    const x = Math.round(w * $("wipe").valueAsNumber / 100);
    ctx.drawImage(source,0,0,w,h,0,0,w,h);
    if (x < w) ctx.drawImage(source,w+x,0,w-x,h,x,0,w-x,h);
    if (clip && !clip.seeking) {
      elapsed = toFrame(clip.currentTime);
      $("time").value = elapsed;
      $("clock").textContent = elapsed+" / "+$("time").max+" такт.";
      $("prev").disabled = elapsed === 0;
      $("next").disabled = elapsed === +$("time").max;
    }
  }
  function wipe(v) {
    $("wipe").value = v;
    $("wipe").setAttribute("aria-valuetext",v+"% модели, "+(100-v)+"% физических ячеек");
    $("viewport").style.setProperty("--split",v+"%");
    $("leftTag").hidden = v < 15;
    $("rightTag").hidden = v > 74;
    $("rule").hidden = v === 0 || v === 100;
    pressed("wipe",v===0 || v===100 ? v : 50);
    frame();
  }
  function loop() {
    frame();
    ticker = clip && !clip.paused && !clip.ended ? requestAnimationFrame(loop) : 0;
  }
  function seek(tick) {
    if (!clip || !ready) return;
    clip.pause();
    const t = Math.max(0,Math.min(+$("time").max,tick));
    $("time").value = t;
    $("clock").textContent = t+" / "+$("time").max+" такт.";
    clip.currentTime = (t + .25) / fps;
  }
  function play() {
    if (!clip || !ready) return;
    if (!clip.paused) {clip.pause(); return;}
    if (elapsed === +$("time").max) clip.currentTime = 0;
    clip.play().catch(syncPlay);
  }
  $("play").onclick = play;
  $("prev").onclick = () => seek(+$("time").value-1);
  $("next").onclick = () => seek(+$("time").value+1);
  $("time").oninput = () => seek($("time").valueAsNumber);
  $("speed").onclick = () => {
    speed = speed === 1 ? .5 : speed === .5 ? .25 : 1;
    $("speed").textContent = speed.toLocaleString("ru-RU")+"×";
    if (clip) clip.playbackRate = speed;
  };
  $("wipe").oninput = () => wipe($("wipe").valueAsNumber);
  document.querySelectorAll("[data-wipe]").forEach(b=>b.onclick=()=>wipe(+b.dataset.wipe));
  for (const [id,label] of Object.entries(titles)) {
    const b = document.createElement("button");
    b.dataset.stage = id;
    const n = document.createElement("small");
    n.textContent = "0"+(built.indexOf(id)+1);
    b.append(n,label);
    $("stages").append(b);
  }
  function show(k) {
    stage = k;
    if(pack && orbit.dataset.model===rig)showTracks();
    ready = false;
    const stamp = ++requestNo, d = detail[rig], item = FIELD.stages[rig+"-"+stage];
    cancelAnimationFrame(ticker);
    ticker = 0;
    if (clip) {
      clip.pause(); clip.removeAttribute("src"); clip.load();
    }
    image = drawing = clip = null;
    elapsed = 0;
    $("loading").hidden = false;
    $("loading").textContent = "Загружаю запись…";
    $("transport").hidden = !item?.ticks;
    $("time").max = item?.ticks || 1;
    $("time").value = 0;
    $("clock").textContent = "";
    pressed("stage",stage);
    $("note").textContent = stage === "rest"
      ? "В этой сцене после взрыва на ходу все "+fmt(info[rig].cells)+" ячеек учтены. Обломков от машины — "+info[rig].pieces+". В таблице ниже есть координаты каждой части."
      : d[stage];
    if (stage === "hit" && rig !== "meridian") {
      const {pieces,cells}=info[rig].tear;
      $("note").textContent+=" Отделилось ячеек — "+fmt(cells)+", обломков — "+fmt(pieces)+".";
    }
    $("launch").textContent = (wheelCmd[stage] || d.cmd[built.indexOf(stage)])+".cmd";
    const failed = () => {
      if (requestNo !== stamp) return;
      $("loading").textContent = "Запись не открылась. Распакуйте всю папку и откройте field.html в Edge или Chrome.";
      $("transport").hidden = true;
    };
    if (!item) {failed();return;}
    function loaded() {
      if (stamp !== requestNo) return;
      const w = clip ? clip.videoWidth : image.naturalWidth;
      const h = clip ? clip.videoHeight : image.naturalHeight;
      if (w !== 2880 || h !== 810) { failed(); return; }
      ready = true; drawing = clip || image;
      $("loading").hidden = true;
      frame(); syncPlay();
    }
    if (!item.ticks) {
      image = new Image();
      image.onload = loaded; image.onerror = failed;
      image.src = media+item.file;
    } else {
      clip = document.createElement("video");
      clip.muted = true; clip.playsInline = true; clip.preload = "auto";
      clip.onloadeddata = loaded; clip.onerror = failed;
      clip.onpause = clip.onended = () => {if(stamp===requestNo){frame();syncPlay();}};
      clip.onseeked = () => {if(stamp===requestNo)frame();};
      clip.onplay = () => {
        if (stamp!==requestNo)return;
        syncPlay();
        if (!ticker) loop();
      };
      clip.src = media+item.file;
      clip.playbackRate = speed;
    }
  }
  document.querySelectorAll("[data-stage]").forEach(b => b.onclick=()=>show(b.dataset.stage));
  // The cutaway uses the same convex fragments and cap neighbours as the game.
  const orbit=$("volume");
  const poses=new Map();
  const view={yaw:.73,pitch:.42,zoom:1};
  const cut={mode:"mesh",part:"all",axis:2,slice:0};
  let gpu=null, pack=null, focus=null, meshDirty=false, pending=false, loadStamp=0;
  function retryHint(e) {
    $("error").hidden=false;
    $("error").textContent="Для разреза нужен WebGL 2. Запись игры доступна выше. "+e.message;
  }
  function draw(dirty=false) {
    meshDirty ||= dirty;
    if (pending || !pack || !gpu) return;
    pending=true;
    requestAnimationFrame(()=>{
      pending=false;
      if (!pack || !gpu) return;
      try {
        if (meshDirty) {
          const mesh=Geometry.build(pack,cut,null);
          gpu.upload(mesh);
          meshDirty=false;
        }
        gpu.draw(view,focus,false,0);
      } catch(e){ retryHint(e); }
    });
  }
  function setDepth(n) {
    if (!pack) return;
    $("cut").max=[pack.nx,pack.ny,pack.nz][cut.axis]-1;
    $("cut").value=n;
    cut.slice=$("cut").valueAsNumber;
    $("depth").textContent=(cut.slice*pack.pitch/1000).toLocaleString("ru-RU",{minimumFractionDigits:1})+" м";
    draw(true);
  }
  function setMode(mode) {
    pressed("mode",mode);
    cut.mode=mode; draw(true);
  }
  function setAxis(n, depth) {
    if (!pack) return;
    pressed("axis",n);
    view.yaw=n===0?1.38:n===1?.7:.35;
    view.pitch=n===1?1.12:.32;
    cut.axis=n;
    setDepth(depth??Math.floor([pack.nx,pack.ny,pack.nz][n]*.5));
  }
  function inside() {
    if (!pack) return;
    home();
    // Open each cover to the first plane exposing the service bay.
    if (rig==="iris") setAxis(1,13);
    else if (rig==="fumarole") setAxis(1,10);
    else setAxis(2,11);
  }
  function home() {
    cut.axis=2;
    pressed("axis",2);
    view.yaw=.75;view.pitch=.42;
    view.zoom=rig==="meridian" ? 1.14 : rig==="iris" ? .79 : .78;
    setDepth(0);
  }
  function zoom(k) {
    view.zoom = Math.max(.45,Math.min(3.2,view.zoom*k));
    draw();
  }
  function turn(dx,dy) {
    view.yaw+=dx; view.pitch=Math.min(1.56, Math.max(-1.56, view.pitch+dy));
    draw();
  }
  const pointers=new Map();
  orbit.onpointerdown=e=>{
    orbit.setPointerCapture(e.pointerId);
    pointers.set(e.pointerId,[e.clientX,e.clientY]);
  };
  orbit.onpointermove=e=>{
    const v=pointers.get(e.pointerId);
    if (!v)return;
    const point=[e.clientX,e.clientY];
    if (pointers.size===1) turn((point[0]-v[0])*.009,(point[1]-v[1])*.009);
    if (pointers.size===2) {
      const o=Array.from(pointers.values()).find(p=>p!==v);
      const size=p=>Math.hypot(p[0]-o[0],p[1]-o[1]);
      zoom(size(point)/Math.max(size(v),2));
    }
    pointers.set(e.pointerId,point);
  };
  orbit.onpointerup=orbit.onpointercancel=orbit.onlostpointercapture=e=>pointers.delete(e.pointerId);
  orbit.addEventListener("wheel",e=>{ e.preventDefault(); zoom(Math.exp(-e.deltaY*.0011)); },{passive:false});
  orbit.onkeydown=e=>{
    const byKey = { ArrowLeft:[-.12,0],ArrowRight:[.12,0],ArrowUp:[0,.12],ArrowDown:[0,-.12] };
    if (byKey[e.key]){e.preventDefault();turn(...byKey[e.key]);}
  };
  $("near").onclick=()=>zoom(1.19);
  $("far").onclick=()=>zoom(1/1.19);
  $("center").onclick=home;
  $("cut").oninput=()=>setDepth($("cut").valueAsNumber);
  $("whole").onclick=()=>setDepth(0);
  $("bay").onclick=inside;
  $("half").onclick=()=>setDepth(Math.ceil(+$("cut").max/2));
  document.querySelectorAll("[data-mode]").forEach(b=>b.onclick=()=>setMode(b.dataset.mode));
  document.querySelectorAll("[data-axis]").forEach(b=>b.onclick=()=>setAxis(+b.dataset.axis));
  new ResizeObserver(()=>draw()).observe(orbit);
  function compareContours(data) {
    const target=$("projections"), size=[pack.nx,pack.ny,pack.nz];
    target.replaceChildren();
    for(const [key,label] of [["top","Сверху"],["side","Сбоку"],["front","Спереди"]]){
      const [[a,b],encoded]=data.masks[key], src=atob(encoded);
      const w=size[a], h=size[b];
      if(src.length!==w*h*8)throw new Error("Повреждён контур "+label);
      const hit=new Uint8Array(w*h);
      for(const group of pack.groups){
        for(const cell of group.cells) hit[cell.xyz[b]*w+cell.xyz[a]]=1;
      }
      const result=document.createElement("figure"), plot=document.createElement("canvas");
      plot.width=w*8; plot.height=h*8;
      const paint=plot.getContext("2d"), image=paint.createImageData(plot.width,plot.height);
      let union=0, shared=0;
      const colors=[[0,0,0,0],[255,152,110,255],[77,199,253,255],[165,201,198,255]];
      for(let y=0;y<plot.height;y++){
        for(let x=0;x<plot.width;x++){
          const visual=(src.charCodeAt(y*w+(x>>3))>>(x&7))&1;
          const state=visual+2*hit[(y>>3)*w+(x>>3)];
          if (!state) continue;
          union++;
          if(state===3)shared++;
          image.data.set(colors[state],4*((plot.height-y-1)*plot.width+x));
        }
      }
      paint.putImageData(image,0,0);
      if(union===0 || data.comparison && Math.abs(data.comparison.silhouettes[key].iou-shared/union)>.000006)
        throw new Error("Расхождение масок "+label);
      const note=document.createElement("figcaption"),value=document.createElement("strong");
      value.textContent=(100*shared/union).toLocaleString("ru-RU",{minimumFractionDigits:1,maximumFractionDigits:1})+"%";
      plot.setAttribute("aria-label",label+" совпадает "+value.textContent);
      note.append(label,value);result.append(plot,note);target.append(result);
    }
  }

  // Depth from the boundary of the model's rest grid, in the chosen direction.
  // Compute from the full model so orbiting or changing the cut can't alter it.
  let rayMode="outline", planes=null;
  function showSurfaces(mode) {
    if(!pack)return;
    rayMode=mode;
    pressed("ray",mode);
    const plain=mode==="outline", probe=$("contacts");
    $("fitTitle").textContent=plain?"Силуэты":"Первое касание";
    $("contourHint").hidden=!plain;
    $("depthHint").hidden=probe.hidden=plain;
    const legend=plain?["Совпадают","Только 3D","Только ячейки"]:["В пределах 10 см","3D ближе","Ячейки ближе"];
    document.querySelectorAll("#fit .legend span").forEach((el,i)=>el.textContent=legend[i]);
    if (plain){compareContours(info[rig]);return;}
    const side=mode==="near"?1:0;
    const target=$("projections"), steps=pack.pitch/25;
    if(!planes){
      const size=[pack.nx,pack.ny,pack.nz];
      const model=Geometry.build(pack,{mode:"mesh",part:"all",slice:0});
      planes=[[0,2,1],[0,1,2],[2,1,0]].map(axes=>({
        ...Rays.trace(pack,model,axes,steps),
        span:size[axes[2]]*pack.pitch
      }));
    }
    target.replaceChildren();
    probe.textContent="Наведите на поверхность или коснитесь её, чтобы измерить глубину.";
    const labels=side?["Сверху","Борт +Z","Спереди"]:["Снизу","Борт −Z","Сзади"];
    let clearMarker=null;
    planes.forEach(({visible,occupied,cols,w,h,span},i)=>{
      const result=document.createElement("figure"), plot=document.createElement("canvas");
      plot.width=w;plot.height=h;
      const paint=plot.getContext("2d"), image=paint.createImageData(w,h);
      const depth=z=>!Number.isFinite(z)?null:side?span-z:z;
      const at=(x,y)=>{
        const v=depth(visible[side][y*w+x]);
        const p=depth(occupied[side][Math.floor(y/steps)*cols+Math.floor(x/steps)]);
        return [v,p,v===null||p===null?null:Math.round(Math.abs(v-p))];
      };
      const distances=[];
      const colors=[[165,201,198],[255,152,110],[77,199,253]];
      let px=0,py=0,biggest=-1;
      for(let y=0;y<h;y++)for(let x=0;x<w;x++){
        const [v,p,d]=at(x,y);
        if(v===null && p===null)continue;
        if(d!==null) {
          distances.push(d);
          if(d>biggest){biggest=d;px=x;py=y;}
        }
        const col=d!==null && d<=100?0:(p===null || v!==null && v<p)?1:2;
        const alpha=!col?156:d===null?255:Math.round(165+90*Math.min(1,d/500));
        const idx=4*((h-1-y)*w+x);
        image.data.set(colors[col],idx);image.data[idx+3]=alpha;
      }
      paint.putImageData(image,0,0);
      if(!distances.length)throw new Error("Пустая проекция");
      distances.sort((a,b)=>a-b);
      const note=document.createElement("figcaption"),value=document.createElement("strong");
      value.textContent="95% ≤ "+fmt(distances[Math.floor((distances.length-1)*.95)])+" мм";
      plot.setAttribute("aria-label",labels[i]+". Начальная точка — максимальная разница. Перемещайтесь стрелками.");
      plot.tabIndex=0;
      const read=z=>z===null?"просвет":fmt(Math.round(z))+" мм";
      function measure(){
        if(clearMarker)clearMarker();
        clearMarker=()=>paint.putImageData(image,0,0);
        const [v,p,d]=at(px,py);
        probe.textContent=labels[i]+" · 3D "+read(v)+" · ячейки "+read(p)+
          (d===null?"":" · разница "+read(d))+" · от границы сетки";
        paint.putImageData(image,0,0);
        paint.strokeStyle="#070b0e";paint.lineWidth=3;
        const y=h-1-py;
        paint.beginPath();paint.arc(px+.5,y+.5,4,0,Math.PI*2);paint.stroke();
        paint.strokeStyle="#fff";paint.lineWidth=1;paint.stroke();
      }
      plot.onfocus=measure;
      plot.onblur=()=>paint.putImageData(image,0,0);
      plot.onpointermove=plot.onpointerdown=e=>{
        const rect=plot.getBoundingClientRect();
        const scale=Math.min(rect.width/w,rect.height/h);
        const x=Math.floor(w/2+(e.clientX-rect.left-rect.width/2)/scale);
        const y=Math.floor(h/2+(e.clientY-rect.top-rect.height/2)/scale);
        if(x<0||x>=w||y<0||y>=h)return;
        px=x;py=h-1-y;
        measure();
      };
      plot.onkeydown=e=>{
        const delta={ArrowDown:[0,-1],ArrowUp:[0,1],ArrowLeft:[-1,0],ArrowRight:[1,0]}[e.key];
        if(!delta)return;
        e.preventDefault();
        px=Math.min(w-1,Math.max(0,px+delta[0]));
        py=Math.min(h-1,Math.max(0,py+delta[1]));
        measure();
      };
      result.className="probe";
      note.append(labels[i],value);result.append(plot,note);target.append(result);
    });
  }
  document.querySelectorAll("[data-ray]").forEach(b=>b.onclick=()=>showSurfaces(b.dataset.ray));

  async function loadVolume() {
    const stamp=++loadStamp;
    const data=info[rig];
    $("error").hidden=true;
    pack=null;
    try {
      if (!poses.has(rig)) poses.set(rig, Geometry.unpack(data.pack));
      const next=await poses.get(rig);
      if (stamp!==loadStamp)return;
      if (next.groups.length!==data.groups || next.occupied.size!==data.cells ||
          next.pitch!==data.pitch) throw new Error("Проверьте версию модели.");
      if (!gpu)gpu=renderer(orbit,data.palette);
      else gpu.setPalette(data.palette);
      pack=next;
      planes=null;
      showSurfaces(rayMode);
      focus=[pack.nx*pack.m*.5,pack.ny*pack.m*(rig==="meridian" ? .48 : .29),pack.nz*pack.m*.5];
      setMode("mesh");
      inside();
      showTracks();
      orbit.dataset.model=rig;
    } catch (e) { if (stamp===loadStamp) retryHint(e); }
  }
  orbit.addEventListener("webglcontextlost",e=>{e.preventDefault();gpu=null;});
  orbit.addEventListener("webglcontextrestored",loadVolume);
  const papers={
    concept:["Концепт","Виды сверху, сбоку и спереди задают пропорции корпуса. Четвёртый ракурс помогает сравнить результат с замыслом."],
    interior:["Внутри","На разрезах видны свободные проходы и узлы. Скрипт переносит просветы в ограниченные зоны корпуса и проверяет, что там нет лишних ячеек."],
    depth:["Глубина","Тональные профили помогают уточнить подъём корпуса. Контуры сверяются с исходным листом проекций."],
    livery:["Окраска","Лист с цветными панелями задаёт рисунок корпуса в игре. Он закреплён за исходными деталями и сохраняется на отделившихся частях."],
    relief:["Рельеф","На одном и том же участке проверяется соответствие линий рельефа цветным панелям."],
    panels:["Панели","Общий лист поверхностей для двух машин. При сколе на открытой грани виден материал среза."],
    normals:["Нормали","Фактура панелей влияет на отражения света. В режиме F3 поверхность повторяет прямые стороны физических ячеек."],
    access:["Люки","По цвету и глубине этого листа заданы сервисные дверцы и лопасти радиатора."]
  };
  const old={
    meridian:["Проекции","На листе программа находит оси, просвет под днищем, ширину арки и положение цветовой полосы."],
    hero:["Концепт","Художественная проверка образа до сборки. Обе версии физики используют один исходный GLB."]
  };
  function sourceSheet(id) {
    const rover=rig==="meridian";
    const shared=["panels","normals","access"].includes(id);
    const dir=rover?"source/":"source/"+(shared?"materials":rig)+"/";
    const [label,caption]=(rover?old:papers)[id];
    pressed("paper",id);
    $("why").textContent=caption;
    $("sheet").alt=label+" · "+info[rig].name;
    $("sheet").src=dir+id+(rover?".preview.jpg":".jpg");
    $("fullSheet").href=dir+id+(rover?".png":".jpg");
    $("prompt").href=dir+(rover&&id==="meridian"?"concept":id)+".txt";
  }
  function sources() {
    const rover=rig==="meridian";
    $("provider").textContent=rover?"ImageGen":"Nano Banana";
    $("limits").textContent=rover?"Отдельная программа строит механические детали по измерениям с листа.":"Измерения с листов задают размеры и пустоты. Для каждого шасси есть свой код, который строит детали и соединяет их в подвижные группы.";
    $("passes").replaceChildren();
    const sheet=rover?old:papers;
    for (const [k,[name]] of Object.entries(sheet)) {
      const b=document.createElement("button");
      b.dataset.paper=k;
      b.textContent=name;
      b.onclick=()=>sourceSheet(k);
      $("passes").append(b);
    }
    sourceSheet(Object.keys(sheet)[0]);
  }
  const trackNames={break:"На ходу",stopped:"На месте",hit:"Попадание",upper:"Сверху",edge:"Скол обода",split:"Раскол корпуса"};
  function pieceSample() {
    const row=info[rig].tracks[$("event").value];
    const part=row.pieces[+$("piece").value];
    const t=+$("age").value, born=part.path[0];
    const p=part.path.findLast(v=>v[0]<=t)||born;
    const dist=(x,y)=>((x-y)/1000).toLocaleString("ru-RU",{minimumFractionDigits:2,maximumFractionDigits:2});
    const travel=Math.hypot(p[1]-born[1],p[3]-born[3]);
    $("ageNow").textContent=t+" / "+row.ticks;
    $("where").textContent=(t<=born[0]?"До отделения":p[4]?"В покое":"В движении")+
      " · по земле "+dist(travel,0)+" м · по высоте "+dist(p[2],born[2])+" м."+
      (row.melted.length?" Отдельно в расплав перешла одна ячейка.":"");
  }
  function showOrigin() {
    if(!pack || !info[rig].tracks)return;
    const row=info[rig].tracks[$("event").value];
    const part=row.pieces[+$("piece").value], g=$("origin").getContext("2d");
    g.clearRect(0,0,880,420);
    const {nx,ny,nz}=pack;
    // The positions are keys in the complete rest packing, even for
    // subassemblies that had turned before the detachment.
    for(const [side,h] of [[0,nz],[1,ny]]){
      const size=Math.min(384/nx,370/h);
      function cell(key) {
        const x=key%nx, y=side?ny-1-Math.floor(key/nx)%ny:Math.floor(key/(nx*ny));
        g.fillRect(220+side*440+size*(x-nx/2),210+size*(y-h/2),size-.42,size-.42);
      }
      g.fillStyle="#557477";pack.occupied.forEach(cell);
      g.fillStyle="#ffb356";part.keys.forEach(cell);
    }
    $("age").max=row.ticks;
    $("age").value=row.ticks;
    $("rawTrace").href="source/tracks/"+row.file;
    pieceSample();
  }
  function showPieces() {
    const row=info[rig].tracks[$("event").value];
    const order=row.pieces.map((p,i)=>i).sort((a,b)=>row.pieces[b].keys.length-row.pieces[a].keys.length);
    $("piece").replaceChildren(...order.map(i=>{
      const p=row.pieces[i];
      const name=rig==="fumarole"?(p.group?"Задняя секция":"Передняя секция"):
        !p.group?"Корпус":rig==="meridian"?"Колесо "+p.group:"Звено "+p.group;
      return new Option("№ "+p.id+" · "+name+" · "+fmt(p.keys.length)+" яч.",i);
    }));
    if($("event").value==="split") {
      const index=row.pieces.findIndex(p=>p.id===646);
      if(index!==-1) $("piece").value=String(index);
    }
    showOrigin();
    if($("event").value==="split") {$("age").value=19;pieceSample();}
  }
  function showTracks() {
    const tracks=info[rig].tracks;
    $("parts").hidden=!tracks;
    if(!tracks || !pack)return;
    const which={low:"hit",high:"upper",roll:"edge",dent:"edge",hit:"hit"}[stage]||"break";
    $("event").replaceChildren(...Object.keys(tracks).map(k=>
       new Option(k==="hit" && rig==="meridian"?"Снизу":trackNames[k],k)));
    $("event").value=which;
    showPieces();
  }
  $("event").onchange=showPieces;
  $("piece").onchange=showOrigin;
  $("age").oninput=pieceSample;
  function select(key) {
    rig=key;
    pressed("rig",rig);
    const data=info[key], d=detail[key];
    document.querySelectorAll(".modelName").forEach(el=>el.textContent=data.name);
    $("calibration").hidden=!data.contact;
    if(data.contact){
      for(const [i,target] of ["principal","diagonal"].entries()){
        $(target).textContent=data.contact.map(r=>(r[i]/10).toLocaleString("ru-RU")).join(" → ")+" см";
      }
    }
    $("class").textContent=d.type;
    $("name").textContent=data.name;
    document.title=data.name+" · Испытания шасси · RTS VOX";
    $("meta").replaceChildren();
    for(const [name,value] of [["ячеек",data.cells],[data.groups===2?"группы":"групп",data.groups],["шаг сетки",data.pitch/10+" см"]]){
      const cell=document.createElement("span"),n=document.createElement("strong");
      n.textContent=typeof value==="string"?value:fmt(value);
      cell.append(n,name); $("meta").append(cell);
    }
    $("wheel").hidden=rig!=="meridian";
    $("pieces").href="source/physics/"+rig+"/moving-remains.csv";
    $("download").href=data.source;
    $("binding").href=data.binding;
    $("sectionHelp").textContent=d.cavity;
    if (rig==="meridian") {
      const a=document.createElement("a");
      a.href="index.html#model";a.textContent="Открыть осмотр колеса ↗";
      a.className="inspect";
      $("sectionHelp").append(" ",a);
    }
    show(built.includes(stage)?stage:"still");
    loadVolume();
    sources();
  }
  document.querySelectorAll("[data-rig]").forEach(b=>b.onclick=()=>select(b.dataset.rig));
  document.addEventListener("keydown",e=>{
    if (e.target!==document.body || !clip || e.metaKey || e.ctrlKey || e.altKey)return;
    if (e.key===" "){ e.preventDefault();play(); }
    else if (e.key==="ArrowLeft" || e.key==="ArrowRight"){
      e.preventDefault();seek(+$("time").value+(e.key==="ArrowLeft"?-1:1));
    }
  });
  document.addEventListener("visibilitychange",()=>{if(document.hidden && clip)clip.pause();});
  const args=new URLSearchParams(location.search);
  const initial=args.get("rig");
  if(built.includes(args.get("stage")))stage=args.get("stage");
  wipe(52);
  select(Object.hasOwn(info,initial)?initial:"iris");
})();

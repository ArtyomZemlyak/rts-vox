"use strict";

const $ = id => document.getElementById(id);
const fmt = n => new Intl.NumberFormat("ru-RU").format(n);
const cache = new Map();
function decoded(pitch) {
  const key = String(pitch);
  if (!cache.has(key)) cache.set(key,Geometry.unpack(DATA.packs[key]));
  return cache.get(key);
}
function materials() {
  const film = $("film");
  if (!DATA.shots.length) {
    film.removeAttribute("src");
    film.removeAttribute("poster");
    film.hidden = true;
  } else {
    film.poster = "media/hero.jpg";
    film.src = "media/meridian.mp4";
  }
  for (const shot of DATA.shots) {
    const figure = document.createElement("figure");
    const a = document.createElement("a");
    const img = document.createElement("img");
    img.src = a.href = "media/" + shot.file;
    img.loading = "lazy";
    img.alt = shot.caption;
    const desc = document.createElement("figcaption");
    desc.textContent = shot.caption;
    a.append(img);
    figure.append(a,desc);
    $("shots").append(figure);
  }
  const metrics = DATA.metrics;
  if (!metrics) {
    $("speed").hidden = true;
    document.querySelector('nav [href="#speed"]').hidden = true;
    return;
  }
  $("method").textContent = metrics.method;
  $("limitations").textContent = metrics.note;
  if (metrics.runs) {
    const raw = document.createElement("a");
    raw.href = "source/runs.json";
    raw.download = "runs.json";
    raw.textContent = "Скачать данные прогонов";
    $("limitations").append(" ",raw);
  }
  const table = document.createElement("table");
  const row = (cells, head, mode) => {
    const tr = document.createElement("tr");
    tr.dataset.view = mode || "";
    cells.forEach((value,i) => {
      const field = document.createElement(head || !i ? "th" : "td");
      if (head || !i) field.scope = head ? "col" : "row";
      field.textContent = value;
      tr.append(field);
    });
    table.append(tr);
  };
  row(metrics.cols,true);
  metrics.rows.forEach(item => row(item.cells,false,item.mode));
  $("results").append(table);
}

function inspect() {
  const canvas = $("viewport");
  let failed = false;
  function fallback(e) {
    if (failed) return;
    failed = true;
    console.error(e);
    const msg = $("fallback");
    msg.hidden = false;
    msg.textContent = "Для осмотра откройте страницу в современном браузере с WebGL 2. Снимки из игры и видео доступны ниже.";
    const img = new Image();
    img.src = DATA.shots.length ? "media/hero.jpg" : "source/hero.preview.jpg";
    img.alt = "Меридиан";
    msg.append(img);
    $("feedback").textContent = "Объёмный просмотр недоступен.";
    document.querySelectorAll("button,input").forEach(control => { control.disabled = true; });
  }
  canvas.addEventListener("webglcontextlost", () => fallback(new Error("Потерян контекст 3D")));
  const state = {mode:"mesh",part:"all",pitch:"200",damage:"intact",slice:0,spin:0};
  const view = {yaw:.64,pitch:.42,zoom:1.04};
  const slice = $("slice"), spin = $("spin");
  let gpu, pack, focus, gen = 0, pending = false, change = true;
  function request(rebuild = false) {
    change ||= rebuild;
    if (pending || failed || !pack) return;
    pending = true;
    window.requestAnimationFrame(() => {
      pending = false;
      if (failed || !pack || String(pack.pitch) !== state.pitch) return;
      try {
        if (change) {
          const damage = DATA.states[state.pitch][state.damage];
          const shell = Geometry.build(pack,state,damage);
          gpu.upload(shell);
          const {total,alive,dented} = shell;
          $("cells").textContent = fmt(alive) + " / " + fmt(total);
          $("feedback").textContent = state.damage === "intact" ?
            "Видимых треугольников " + fmt(shell.shell.length/21) + ". Размер ячейки " + pack.pitch/10 + " см." :
            "Утрачено ячеек " + fmt(total-alive) + ", с вмятинами " + fmt(dented) + ". Удар на высоте " +
            fmt(damage.contactMm/10) + " см." + (damage.wheelLoss ? " Центр потерь на колесе " + fmt(damage.meanMm/10) + " см." : "");
          canvas.dataset.triangles = String(shell.shell.length/21);
          canvas.dataset.edges = String(shell.lines.length/14);
          canvas.dataset.lost = String(total-alive);
          canvas.dataset.dents = String(dented);
          change = false;
        }
        gpu.draw(view,focus,state.part === "wheel",state.spin*Math.PI/180);
        canvas.dataset.frame = String(Number(canvas.dataset.frame || "0")+1);
        canvas.dataset.ready = state.pitch;
        canvas.dataset.shown = [state.pitch,state.part,state.damage,state.mode].join("/");
      } catch (e) { fallback(e); }
    });
  }
  function sync() {
    document.querySelectorAll("[data-control] button").forEach(b => {
      b.setAttribute("aria-pressed", String(state[b.parentNode.dataset.control] === b.dataset.val));
    });
    $("object").textContent = {all:"Ровер", wheel:"Переднее левое колесо", hull:"Корпус"}[state.part];
    $("stage-mode").textContent = {mesh:"3D",grid:"3D и сетка",voxels:"Воксели"}[state.mode];
    $("depth").textContent = state.slice*(Number(state.pitch)/10) + " см";
    spin.disabled = state.part === "hull";
    $("rotation").textContent = spin.disabled ? "—" : state.spin + "°";
    spin.value = state.spin;
    if (!pack) return;
    const part = state.part === "wheel" ? pack.groups[2] : state.part === "hull" ? pack.groups[0] : null;
    focus = part ? part.centre : [pack.nx*pack.m*.5,2.77,pack.nz*pack.m*.5];
    const start = part ? part.lo[2] : 0;
    slice.min = start;
    slice.max = (part ? part.hi[2] : pack.nz)-1;
    state.slice = Math.min(Number(slice.max), Math.max(start,state.slice));
    slice.value = state.slice;
    $("depth").textContent = (state.slice-start)*(pack.pitch/10) + " см";
  }
  async function load() {
    const id = ++gen, pitch = state.pitch;
    pack = null;
    delete canvas.dataset.ready;
    $("feedback").textContent = "Читаю данные из игрового пакета…";
    try {
      const next = await decoded(pitch);
      if (gen !== id) return;
      for (const d of Object.values(DATA.states[pitch])) {
        if (d.mm !== next.pitch || d.before !== next.groups[2].cells.length ||
            !d.lost.every(key=>next.occupied.has(key)) ||
            !d.dents.every(([key,work,cost])=>next.occupied.has(key) && cost > 0 && work >= 0)) {
          throw new Error("Сохранение не совпадает с моделью");
        }
      }
      pack = next;
      sync();
      request(true);
    } catch (e) { fallback(e); }
  }
  function reset() {
    const wheel = state.part === "wheel";
    view.zoom = 1.04;
    view.pitch = wheel ? .18 : .42;
    view.yaw = wheel ? .32 : .64;
  }
  function zoom(k) {
    view.zoom = Math.max(.52,Math.min(4.5,view.zoom*k));
    request();
  }
  function orbit(dx,dy) {
    view.yaw += dx;
    view.pitch = Math.max(-1.5,Math.min(Math.PI*.5,view.pitch+dy));
    request();
  }
  document.querySelectorAll("[data-control] button").forEach(b => {
    b.addEventListener("click", () => {
      const key = b.parentNode.dataset.control;
      const val = b.dataset.val;
      if (key === "pitch") state.slice = Math.round(state.slice*Number(state.pitch)/Number(val));
      state[key] = val;
      if (key === "part") { reset(); state.slice = 0; }
      if (key === "pitch") {
        load();
        sync();
      } else {
        sync();
        request(true);
      }
    });
  });
  spin.oninput = () => { state.spin = spin.valueAsNumber; sync(); request(); };
  slice.oninput = () => { state.slice = slice.valueAsNumber; sync(); request(true); };
  $("minus").onclick = () => zoom(1/1.2);
  $("plus").onclick = () => zoom(1.2);
  $("rest").onclick = () => { reset(); request(); };
  $("side").onclick = () => { view.pitch = view.yaw = 0; view.zoom = 1.13; request(); };
  $("top").onclick = () => { view.pitch = Math.PI*.5; view.yaw = 0; view.zoom = 1.1; request(); };
  const drag = new Map();
  canvas.onpointerdown = e => {
    canvas.focus({preventScroll:true});
    canvas.setPointerCapture(e.pointerId);
    drag.set(e.pointerId,[e.clientX,e.clientY]);
  };
  canvas.onpointerup = canvas.onpointercancel = canvas.onlostpointercapture = e => drag.delete(e.pointerId);
  canvas.onpointermove = e => {
    const prev = drag.get(e.pointerId);
    if (!prev) return;
    const x = e.clientX, y = e.clientY;
    if (drag.size === 1) orbit((x-prev[0])*.009,(y-prev[1])*.009);
    else {
      const [,p] = [...drag.entries()].find(([id]) => id !== e.pointerId);
      zoom(Math.hypot(x-p[0],y-p[1])/Math.max(1,Math.hypot(prev[0]-p[0],prev[1]-p[1])));
    }
    drag.set(e.pointerId,[x,y]);
  };
  canvas.addEventListener("wheel", e => {
    e.preventDefault();
    zoom(Math.exp(-Math.max(-180,Math.min(180,e.deltaY))*.0018));
  },{passive:false});
  canvas.onkeydown = e => {
    const keys = {ArrowLeft:[-.14,0],ArrowRight:[.14,0],ArrowUp:[0,.12],ArrowDown:[0,-.12]};
    if (Object.hasOwn(keys,e.key)) orbit(...keys[e.key]);
    else if (e.key === "+" || e.key === "=") zoom(1.2);
    else if (e.key === "-" || e.key === "_") zoom(1/1.2);
    else return;
    e.preventDefault();
  };
  new ResizeObserver(() => request()).observe(canvas);
  try {
    gpu = renderer(canvas,DATA.palette);
    sync();
    load();
  } catch (e) { fallback(e); }
}
materials();
inspect();

// Compare the source GLB silhouette to the *actual* occupied cells. The source
// scan is exported by mesh_accuracy.py. It is not derived from the display mesh.
async function projections() {
  const packs = await Promise.all([decoded(200),decoded(100)]);
  const buttons = [...document.querySelectorAll("[data-plane]")];
  const colours = [[0,0,0,0],[255,143,95,255],[69,205,232,255],[152,167,179,255]];
  function draw(key) {
    const [a,b,stride,rows,encoded] = DATA.views[key];
    const bits = Uint8Array.from(atob(encoded), c=>c.charCodeAt(0));
    for (const pack of packs) {
      const {pitch,groups} = pack, n = pitch/10;
      const select = key === "rim" ? [groups[1]] : groups;
      const dim = [pack.nx, pack.ny, pack.nz];
      const w = Math.max(stride*8,n*(key==="rim"?select[0].hi[a]:dim[a]));
      const h = Math.max(rows,n*(key==="rim"?select[0].hi[b]:dim[b]));
      const cellStride = Math.ceil(w/n);
      const occ = new Uint8Array(cellStride*Math.ceil(h/n));
      for (const group of select) for (const {xyz} of group.cells) occ[xyz[a]+xyz[b]*cellStride] = 2;
      const canvas = $("mask"+pitch);
      canvas.width = w;
      canvas.height = h;
      const ctx = canvas.getContext("2d");
      const image = ctx.createImageData(w,h);
      const counts = [0,0,0,0];
      for (let y=0;y<h;y++) {
        const row = Math.floor(y/n)*cellStride;
        for (let x=0;x<w;x++) {
          const bit = (x < stride*8 && y < rows) ? (bits[y*stride+(x>>3)]>>(x%8))&1 : 0;
          const code = bit + occ[row+Math.floor(x/n)];
          counts[code]++;
          if (code) image.data.set(colours[code],4*(w*(h-y-1)+x));
        }
      }
      ctx.putImageData(image,0,0);
      const iou = counts[3]/(counts[1]+counts[2]+counts[3]);
      const text = fmt(Math.round(1000*iou)/10)+" %";
      $("score"+pitch).textContent = text;
      canvas.setAttribute("aria-label", pitch/10+" см. Совпадение силуэта "+text+
        ". Только в модели "+fmt(counts[1])+" см², только в физике "+fmt(counts[2])+" см².");
      canvas.dataset.iou = iou.toFixed(5);
    }
    for (const b of buttons) b.setAttribute("aria-pressed",String(key===b.dataset.plane));
  }
  for (const b of buttons) b.onclick = ()=>draw(b.dataset.plane);
  draw("rim");
}
projections().catch(e=>{ console.error(e); $("accuracy").hidden=true; });

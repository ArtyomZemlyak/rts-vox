/* Maps the original catalog to the same integer XZ footprints as studio_library.py.
 * All internal units are decimetres. The rendered geometry never drives a save. */
"use strict";
function studioLayout(data, plan={}) {
  const schema = "studio-plan/1", byId = new Map(data.items.map(m => [m.id, m]));
  const cell = plan.terrain?.cell ?? 32;
  const n = plan.terrain?.cells?.length ?? plan.terrain?.rows?.length ?? 16;
  const side=n*cell, lo=32, hi=side-lo, limits={count:24,blocks:384,bodies:8};
  const rotated = new WeakMap();
  const hasKeys = (v, allowed) => v !== null && typeof v === "object" && !Array.isArray(v)
    && Object.keys(v).every(key => allowed.includes(key));
  const fail = message => { throw new Error(message); };

  if (![16,32,64].includes(cell) || !Number.isInteger(n) || n<8 || n>64 || side<512 || side>2048)
    fail("Нужна сетка Studio от 8 до 64 ячеек, стороной от 51,2 до 204,8 м");
  const rect = b => Array.isArray(b) && b.length===4 &&
    b.every(v=>Number.isInteger(v)&&v>=0&&v<=side) && b[0]<b[2] && b[1]<b[3];
  const reserved=plan.reserved===undefined?[]:plan.reserved;
  if(!Array.isArray(reserved) || reserved.length>128 || !reserved.every(rect))
    fail("Проверьте границы зарезервированных полос");
  const extra={};
  if("reserved" in plan) extra.reserved=reserved;
  if("focus" in plan) {
    if(!Array.isArray(plan.focus)||plan.focus.length!==2||!plan.focus.every(x=>Number.isInteger(x)&&x>=lo&&x<hi))
      fail("Точка обзора выходит за границы участка");
    extra.focus=plan.focus;
  }
  if("seed" in plan) {
    if(!Number.isInteger(plan.seed)||plan.seed<0||plan.seed>4294967295) fail("Проверьте зерно генератора");
    extra.seed=plan.seed;
  }

  function source(p) {
    const entry = byId.get(p.id);
    if (!entry) fail("Нет такой модели в библиотеке");
    const shape = entry.models.find(s => s.scale === p.scale && s.variant === p.variant);
    if (!shape) fail("Неподдерживаемый вариант или масштаб модели «" + entry.title + "»");
    if (!Number.isInteger(p.yaw) || p.yaw < 0 || p.yaw > 3) fail("Поворот должен быть от 0 до 3");
    return shape;
  }
  function turned(s) {
    const depth = s.size[2];
    return {...s, size:[depth, s.size[1], s.size[0]], step:[s.step[1], s.step[0]],
      boxes:s.boxes?.map(([x,y,z,X,Y,Z,m,owner]) => [depth-Z,y,x,depth-z,Y,X,m,owner])};
  }
  function model(p) {
    const src = source(p);
    if (!rotated.has(src)) rotated.set(src, [src]);
    const angles = rotated.get(src);
    while (angles.length <= p.yaw) angles.push(turned(angles[angles.length-1]));
    return angles[p.yaw];
  }
  function clean(p) {
    if (!hasKeys(p, ["id","at","yaw","variant","scale","allied"]) || typeof p.id !== "string")
      fail("Некорректное размещение в плане");
    if (!Array.isArray(p.at) || p.at.length !== 2 || !p.at.every(Number.isSafeInteger))
      fail("Координаты X и Z указываются целыми дециметрами");
    const {id,variant="default",scale=1,yaw=0} = p;
    const expanded = {id,variant,scale,yaw,at:p.at.slice()};
    source(expanded);
    if ("allied" in p) {
      if (typeof p.allied!=="boolean" || byId.get(id).type==="object")
        fail("Сторону можно назначить только зданию или технике");
      expanded.allied=p.allied;
    }
    return expanded;
  }
  const budget = list => list.reduce((b, p) => {
    b.count++;
    if (byId.get(p.id).type === "object") {
      // The world editor carries only dimensions and a count alongside its own physical catalogue.
      const shape=model(p);
      b.blocks += shape.blockCount ?? shape.boxes.length;
    } else if (byId.get(p.id).type !== "stock") b.bodies++;
    return b;
  }, {count:0,blocks:0,bodies:0});

  const surfaces={grass:["Луг","#586d54"],natural:["По умолчанию · луг","#586d54"],rock:["Порода","#64707f"],
    sand:["Песок","#c09d6c"],ore:["Гравий","#86776d"]};
  function blank() {
    return Array.from({length:n},()=>Array.from({length:n},()=>[80,"grass"]));
  }
  function readTerrain(terrain) {
    if (terrain===undefined) return null;
    if (hasKeys(terrain,["cell","rows","legend"]) && Array.isArray(terrain.rows)
        && terrain.rows.length===n && terrain.legend && typeof terrain.legend==="object") {
      const cells=terrain.rows.map(row=>{
        if(typeof row!=="string"||row.length>2*n) fail("Некорректная строка рельефа");
        return [...row].map(k=>terrain.legend[k]);
      });
      terrain={cell:terrain.cell,cells};
    }
    if (!hasKeys(terrain,["cell","cells"]) || terrain.cell!==cell ||
        !Array.isArray(terrain.cells) || terrain.cells.length!==n)
      fail("Проверьте формат рельефа Studio");
    return terrain.cells.map(row=>{
      if(!Array.isArray(row) || row.length!==n) fail("Некорректная строка высот");
      return row.map(tile=>{
        if(!Array.isArray(tile) || tile.length!==2 || !Number.isInteger(tile[0])
            || tile[0]<1 || tile[0]>383 || typeof tile[1]!=="string"
            || !Object.hasOwn(surfaces,tile[1])) fail("Неверная высота или поверхность участка");
        return tile.slice();
      });
    });
  }
  function ground(map, x, z) {
    return map ? map[Math.floor(z/cell)][Math.floor(x/cell)][0] : 80;
  }
  function affected(a,b,depth) {
    const keys=new Set(), count=Math.max(1,Math.abs(b[0]-a[0]),Math.abs(b[1]-a[1]));
    for(let k=0;k<=count;k++) {
      const [x,z]=a.map((v,i)=>Math.round(v+(b[i]-v)*k/count));
      for(let i=Math.max(0,x-depth);i<=Math.min(n-1,x+depth);i++)
        for(let j=Math.max(0,z-depth);j<=Math.min(n-1,z+depth);j++)
          keys.add(j*n+i);
    }
    return keys;
  }
  function brush(map,cells,material,height) {
    if(!cells.size) return map;
    const result=(map || blank()).map(r=>r.slice());
    for(const k of cells) {
      const i=k%n, j=Math.floor(k/n);
      const [y,m]=result[j][i];
      result[j][i]=[height??y,material??m];
    }
    return result;
  }
  function check(list,map=null) {
    const b = budget(list);
    if (b.count > limits.count) return "В плане можно разместить до 24 элементов";
    if (b.bodies > limits.bodies) return "Уже занято 8 мест для зданий и техники";
    if (b.blocks > limits.blocks) return "Деталей окружения сверх лимита — " + (b.blocks - limits.blocks);
    const rects = reserved.map(box=>[...box,"Резерв"]);
    for (const p of list) {
      const [x,z] = p.at, [w,,d] = model(p).size;
      if (x < lo || z < lo || x+w > hi || z+d > hi) return "Объект выходит за границы площадки";
      const base=ground(map,x,z);
      if(base+model(p).size[1]>384) return "Верх модели выходит за пределы мира";
      if(map) for(let j=Math.floor(z/cell); j*cell<z+d; j++)
        for(let i=Math.floor(x/cell); i*cell<x+w; i++)
          if(map[j][i][0]!==base) return "Нужна ровная площадка под модель «"+byId.get(p.id).title+"»";
      for (const [a,c,u,v,title] of rects)
        if (x < u && x+w > a && z < v && z+d > c)
          return "Пересечение с объектом «" + title + "»";
      rects.push([x,z,x+w,z+d,byId.get(p.id).title]);
    }
    return "";
  }
  function read(plan) {
    if (!hasKeys(plan, ["schema","placements","terrain","version"]) || ("version" in plan && plan.version!==1) || plan.schema !== schema || !Array.isArray(plan.placements))
      fail("Потребуется файл размещений studio-plan/1");
    if (plan.placements.length > limits.count) fail("Слишком много объектов в плане");
    const list = plan.placements.map(clean);
    const reason = check(list,readTerrain(plan.terrain));
    if (reason) fail(reason);
    return list;
  }
  function write(list,map=null) {
    const plan = {schema, version:1, placements:list};
    // Persist expanded placements together with the original exclusion zones.
    if(map) plan.terrain={cell,cells:map};
    plan.placements = read(plan);
    return JSON.stringify({...plan,...extra}, null, 2) + "\n";
  }
  function initial(id) {
    const entry = byId.get(id);
    if (!entry) fail("Неизвестная модель");
    return {id,at:[0,0],variant:entry.variants[0],scale:entry.scales[0],yaw:0};
  }
  function center(p) {
    const [w,,d] = model(p).size;
    return [p.at[0]+w/2,p.at[1]+d/2];
  }
  function place(p, [x,z], step=1) {
    const [w,,d] = model(p).size;
    const at = [x-w/2,z-d/2].map(a => Math.round(a/step)*step);
    return {...p,at};
  }
  // Nearest legal translation is on the domain edge, another rect edge, or
  // the original coordinate. Enumerate those intersections, never scan a grid.
  function fit(list, p, near=center(p), gap=0, map=null) {
    const [w,,d] = model(p).size, wanted = place(p,near).at;
    const xs = new Set([lo,hi-w,wanted[0]]), zs = new Set([lo,hi-d,wanted[1]]);
    const total=budget([...list,p]);
    if(Object.keys(limits).some(k=>total[k]>limits[k])) return null;
    if(map) for(let i=1;i<n;i++) {
      xs.add(i*cell);xs.add(i*cell-w);
      zs.add(i*cell);zs.add(i*cell-d);
    }
    for (const [x,z,X,Z] of reserved) {
      xs.add(x-w-gap); xs.add(X+gap); zs.add(z-d-gap); zs.add(Z+gap);
    }
    for (const q of list) {
      const [x,z] = q.at, [u,,v] = model(q).size;
      xs.add(x-w-gap); xs.add(x+u+gap);
      zs.add(z-d-gap); zs.add(z+v+gap);
    }
    let best, score = Infinity;
    for (const x of xs) for (const z of zs) {
      const dist = (x-wanted[0])**2 + (z-wanted[1])**2;
      if (dist >= score || x < lo || x+w > hi || z < lo || z+d > hi) continue;
      const candidate = {...p,at:[x,z]};
      if (!check([...list,candidate],map)) {
        best = candidate;
        score = dist;
      }
    }
    return best || (gap ? fit(list,p,near,0,map) : null);
  }
  return {cell,n,side,reserved,rect,clean,hasKeys,ground,brush,affected,surfaces,readTerrain,model, byId, limits, lo, hi, check, center, place, fit, budget, read, write, initial};
}

if(typeof module!=="undefined") module.exports=studioLayout;

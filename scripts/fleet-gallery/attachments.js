"use strict";

const Assembly = (() => {
  const PALETTE = [
    "#4f9cc8", "#d97a54", "#59b88a", "#b584d6",
    "#cfa54e", "#56b6c2", "#d46a88", "#89b55c",
    "#6f88d6", "#c98a63", "#4da8a0", "#c474b4",
    "#9ea852", "#5d91b8", "#d18275", "#76a89a"
  ];

  const EXACT = {
    chassis: "Шасси", hull: "Корпус", body: "Корпус", base: "Основание",
    frame: "Рама", core: "Ядро", root: "Основа", turret: "Башня",
    head: "Голова", gun: "Орудие", cannon: "Пушка", barrel: "Ствол",
    muzzle: "Дуло", mantlet: "Маска орудия", breech: "Казённик",
    launcher: "Пусковая", rack: "Стойка", pod: "Гондола", missile: "Ракета",
    silo: "Шахта", hatch: "Люк", lid: "Крышка", door: "Створка",
    gate: "Ворота", ramp: "Аппарель", shield: "Щит", armor: "Броня",
    armour: "Броня", plate: "Плита", skirt: "Экран", fender: "Крыло",
    bumper: "Бампер", track: "Гусеница", tread: "Гусеница", tracks: "Гусеницы",
    bogie: "Тележка", wheel: "Колесо", axle: "Ось", hub: "Ступица",
    leg: "Нога", hip: "Бедро", thigh: "Бедро", femur: "Бедро",
    knee: "Колено", shin: "Голень", tibia: "Голень", ankle: "Щиколотка",
    foot: "Стопа", paw: "Опора", claw: "Опора", toe: "Опора",
    strut: "Стойка", piston: "Поршень", arm: "Манипулятор", boom: "Стрела",
    crane: "Кран", gantry: "Портал", tower: "Башня", mast: "Мачта",
    pylon: "Пилон", column: "Колонна", pillar: "Колонна", pedestal: "Пьедестал",
    plinth: "Постамент", ring: "Погон", bearing: "Погон", mount: "Лафет",
    cradle: "Люлька", carriage: "Лафет", neck: "Шейка", collar: "Воротник",
    reactor: "Реактор", generator: "Генератор", turbine: "Турбина",
    coil: "Катушка", capacitor: "Конденсатор", battery: "Батарея",
    engine: "Привод", drive: "Привод", motor: "Мотор", thruster: "Двигатель",
    exhaust: "Выхлоп", vent: "Вентиляция", cooler: "Радиатор", radiator: "Радиатор",
    chimney: "Труба", stack: "Труба", tank: "Бак", reservoir: "Бак",
    cell: "Ячейка", vault: "Хранилище", storage: "Отсек", bay: "Отсек",
    depot: "Склад", radar: "Радар", dish: "Антенна", antenna: "Антенна",
    sensor: "Сенсор", scanner: "Сканер", beacon: "Маяк", cab: "Рубка",
    cabin: "Рубка", cockpit: "Кабина", bridge: "Мостик", deck: "Палуба",
    platform: "Платформа", pad: "Площадка", roof: "Крыша", canopy: "Кожух",
    cap: "Колпак", wing: "Крыло", fin: "Стабилизатор", rotor: "Ротор",
    emitter: "Излучатель", projector: "Проектор", prong: "Захват",
    fork: "Вилка", jaw: "Захват", clamp: "Зажим", sponson: "Спонсон",
    cheek: "Щёка", spine: "Хребет", tail: "Хвост", nose: "Нос",
    prow: "Нос", stern: "Корма", side: "Борт", flank: "Борт",
    wall: "Стенка", arch: "Арка", beam: "Балка", brace: "Распорка",
    pipe: "Трубопровод", conduit: "Канал", module: "Модуль", unit: "Блок",
    pack: "Блок", drum: "Барабан", spool: "Катушка", bowl: "Чаша",
    basin: "Чаша", cup: "Чаша", blade: "Отвал", dozer: "Отвал",
    segment: "Секция", section: "Секция", part: "Деталь",
    visor: "Козырёк", crest: "Гребень", hood: "Капот", cowl: "Обтекатель",
    housing: "Кожух", casing: "Кожух", shell: "Оболочка",
    shoulder: "Плечо", elbow: "Локоть", wrist: "Кисть",
    upper: "Верх", lower: "Низ", top: "Верх", bottom: "Низ",
    front: "Перед", rear: "Корма", back: "Задняя часть",
    mid: "Середина", middle: "Середина", center: "Центр", centre: "Центр"
  };

  const MODS = {
    left: "лев.", l: "лев.", right: "прав.", r: "прав.",
    front: "перед.", fore: "перед.", f: "перед.",
    rear: "зад.", back: "зад.", aft: "зад.", b: "зад.",
    mid: "сред.", middle: "сред.", center: "центр", centre: "центр", c: "центр",
    upper: "верх", top: "верх", up: "верх", u: "верх",
    lower: "низ", bottom: "низ", low: "низ",
    inner: "внутр.", outer: "внеш.", main: "осн.", aux: "доп.", sub: "доп.",
    fl: "ПЛ", fr: "ПП", rl: "ЗЛ", rr: "ЗП", bl: "ЗЛ", br: "ЗП", ml: "СЛ", mr: "СП",
    lf: "ПЛ", rf: "ПП", lr: "ЗЛ", lb: "ЗЛ", rb: "ЗП"
  };

  const POSITIONAL = new Set([
    "upper", "lower", "top", "bottom", "front", "rear", "back", "mid", "middle", "center", "centre"
  ]);

  const hexRgb = s => s.replace("#", "").match(/../g).map(ch => parseInt(ch, 16) / 255);
  const vSub = (a, b) => [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
  const vScale = (a, s) => [a[0] * s, a[1] * s, a[2] * s];
  const vLen = a => Math.hypot(a[0], a[1], a[2]);
  const vUnit = a => vScale(a, 1 / Math.max(1e-8, vLen(a)));
  const xform = (m, p) => [
    m[12] + m[0] * p[0] + m[4] * p[1] + m[8] * p[2],
    m[13] + m[1] * p[0] + m[5] * p[1] + m[9] * p[2],
    m[14] + m[2] * p[0] + m[6] * p[1] + m[10] * p[2]
  ];

  function humanizeMember(raw) {
    if (!raw || /[а-яё]/i.test(raw)) return raw || "";
    const low = raw.trim().toLowerCase();
    if (EXACT[low]) return EXACT[low];
    const parts = raw
      .replace(/([a-z])([A-Z])/g, "$1_$2")
      .replace(/([a-zA-Z])(\d)/g, "$1_$2")
      .replace(/(\d)([a-zA-Z])/g, "$1_$2")
      .toLowerCase()
      .split(/[_:\-\s./]+/)
      .filter(Boolean);
    const nouns = [];
    const mods = [];
    const nums = [];
    const extra = [];
    const hasCoreNoun = parts.some(t => EXACT[t] && !POSITIONAL.has(t));
    for (const t of parts) {
      if (/^\d+$/.test(t)) nums.push(String(Number(t)));
      else if (EXACT[t] && (!POSITIONAL.has(t) || !hasCoreNoun)) nouns.push(EXACT[t]);
      else if (MODS[t]) mods.push(MODS[t]);
      else extra.push(t);
    }
    if (!nouns.length && !mods.length) return raw;
    const head = (nouns.shift() || mods.shift() || raw);
    const headTitled = head.charAt(0).toUpperCase() + head.slice(1);
    const tail = [
      ...nouns.map(s => s.toLowerCase()),
      ...mods,
      ...extra
    ];
    const numbered = nums.length ? headTitled + " " + nums.join(".") : headTitled;
    return tail.length ? numbered + " · " + tail.join(", ") : numbered;
  }

  function pushBox(pos, norm, idx, x0, y0, z0, x1, y1, z1) {
    const faces = [
      [[x0, y0, z0], [x0, y0, z1], [x0, y1, z1], [x0, y1, z0], [-1, 0, 0]],
      [[x1, y0, z1], [x1, y0, z0], [x1, y1, z0], [x1, y1, z1], [1, 0, 0]],
      [[x0, y0, z0], [x1, y0, z0], [x1, y0, z1], [x0, y0, z1], [0, -1, 0]],
      [[x0, y1, z1], [x1, y1, z1], [x1, y1, z0], [x0, y1, z0], [0, 1, 0]],
      [[x1, y0, z0], [x0, y0, z0], [x0, y1, z0], [x1, y1, z0], [0, 0, -1]],
      [[x0, y0, z1], [x1, y0, z1], [x1, y1, z1], [x0, y1, z1], [0, 0, 1]]
    ];
    for (const [a, b, c, d, n] of faces) {
      const base = pos.length / 3;
      for (const v of [a, b, c, d]) {
        pos.push(v[0], v[1], v[2]);
        norm.push(n[0], n[1], n[2]);
      }
      idx.push(base, base + 1, base + 2, base, base + 2, base + 3);
    }
  }

  function finalizeMesh(pos, norm, idx) {
    if (!idx.length) return null;
    const IndexType = pos.length / 3 > 65535 ? Uint32Array : Uint16Array;
    return {
      pos: new Float32Array(pos),
      normal: new Float32Array(norm),
      indices: new IndexType(idx)
    };
  }

  function buildLinkGeometry(link, frame, frameMembers) {
    const [nx, ny] = frame.size;
    const posA = [], normA = [], idxA = [];
    const posB = [], normB = [], idxB = [];
    const linePos = [], lineSide = [];
    let wx = 0, wy = 0, wz = 0;
    const t = 0.28;
    for (let k = 0; k < link.count; k++) {
      const base = k * 4;
      const x = link.pins[base];
      const y = link.pins[base + 1];
      const z = link.pins[base + 2];
      const axis = link.pins[base + 3];
      const loIdx = (z * ny + y) * nx + x;
      const aIsLo = frameMembers[loIdx] === link.a;
      const cx = x + 0.5 + (axis === 0 ? 0.5 : 0);
      const cy = y + 0.5 + (axis === 1 ? 0.5 : 0);
      const cz = z + 0.5 + (axis === 2 ? 0.5 : 0);
      const loMin = [cx - t, cy - t, cz - t];
      const loMax = [cx + t, cy + t, cz + t];
      const hiMin = [cx - t, cy - t, cz - t];
      const hiMax = [cx + t, cy + t, cz + t];
      const c = axis === 0 ? cx : axis === 1 ? cy : cz;
      loMin[axis] = c - 0.14;
      loMax[axis] = c + 0.04;
      hiMin[axis] = c - 0.04;
      hiMax[axis] = c + 0.14;
      if (aIsLo) {
        pushBox(posA, normA, idxA, loMin[0], loMin[1], loMin[2], loMax[0], loMax[1], loMax[2]);
        pushBox(posB, normB, idxB, hiMin[0], hiMin[1], hiMin[2], hiMax[0], hiMax[1], hiMax[2]);
      } else {
        pushBox(posB, normB, idxB, loMin[0], loMin[1], loMin[2], loMax[0], loMax[1], loMax[2]);
        pushBox(posA, normA, idxA, hiMin[0], hiMin[1], hiMin[2], hiMax[0], hiMax[1], hiMax[2]);
      }
      const w = xform(frame.transform, [cx, cy, cz]);
      wx += w[0]; wy += w[1]; wz += w[2];
      linePos.push(w[0], w[1], w[2], w[0], w[1], w[2]);
      lineSide.push(0, 0, 0, 1, 0, 0);
    }
    const inv = 1 / Math.max(1, link.count);
    return {
      meshA: finalizeMesh(posA, normA, idxA),
      meshB: finalizeMesh(posB, normB, idxB),
      lines: link.count ? { pos: new Float32Array(linePos), side: new Float32Array(lineSide) } : null,
      worldCentre: [wx * inv, wy * inv, wz * inv]
    };
  }

  function pushClamp(pos, norm, idx, x, y, z) {
    pushBox(pos, norm, idx, x - 0.03, y + 0.33, z + 0.33, x + 1.03, y + 0.67, z + 0.67);
    pushBox(pos, norm, idx, x + 0.33, y - 0.03, z + 0.33, x + 0.67, y + 1.03, z + 0.67);
    pushBox(pos, norm, idx, x + 0.33, y + 0.33, z - 0.03, x + 0.67, y + 0.67, z + 1.03);
  }

  function buildSocketGeometry(pairs, parentFrame, childFrame) {
    const posP = [], normP = [], idxP = [];
    const posC = [], normC = [], idxC = [];
    const linePos = [], lineSide = [];
    let wx = 0, wy = 0, wz = 0;
    for (const [px, py, pz, qx, qy, qz] of pairs) {
      pushClamp(posP, normP, idxP, px, py, pz);
      pushClamp(posC, normC, idxC, qx, qy, qz);
      const wp = xform(parentFrame.transform, [px + 0.5, py + 0.5, pz + 0.5]);
      const wq = xform(childFrame.transform, [qx + 0.5, qy + 0.5, qz + 0.5]);
      wx += (wp[0] + wq[0]) * 0.5;
      wy += (wp[1] + wq[1]) * 0.5;
      wz += (wp[2] + wq[2]) * 0.5;
      linePos.push(wp[0], wp[1], wp[2], wq[0], wq[1], wq[2]);
      lineSide.push(0, 0, 0, 1, 0, 0);
    }
    const inv = 1 / Math.max(1, pairs.length);
    return {
      meshParent: finalizeMesh(posP, normP, idxP),
      meshChild: finalizeMesh(posC, normC, idxC),
      lines: pairs.length ? { pos: new Float32Array(linePos), side: new Float32Array(lineSide) } : null,
      worldCentre: [wx * inv, wy * inv, wz * inv]
    };
  }

  function buildMemberFaces(frame, frameMembers, memberCount) {
    const [nx, ny, nz] = frame.size;
    const roles = frame.tags;
    const stride = nx * ny;
    const buckets = Array.from({ length: memberCount }, () => ({
      buf: new ArrayBuffer(2048),
      u16: null,
      u8: null,
      count: 0,
      sx: 0, sy: 0, sz: 0, cells: 0
    }));
    for (const b of buckets) {
      b.u16 = new Uint16Array(b.buf);
      b.u8 = new Uint8Array(b.buf);
    }
    function pushFace(b, x, y, z, dir, seam) {
      const cap = b.buf.byteLength / 8;
      if (b.count === cap) {
        const next = new ArrayBuffer(b.buf.byteLength * 2);
        new Uint8Array(next).set(b.u8);
        b.buf = next;
        b.u16 = new Uint16Array(next);
        b.u8 = new Uint8Array(next);
      }
      const o16 = b.count * 4;
      const o8 = b.count * 8;
      b.u16[o16] = x;
      b.u16[o16 + 1] = y;
      b.u16[o16 + 2] = z;
      b.u8[o8 + 6] = dir;
      b.u8[o8 + 7] = seam ? 4 : 0;
      b.count++;
    }
    for (let z = 0, i = 0; z < nz; z++) {
      for (let y = 0; y < ny; y++) {
        for (let x = 0; x < nx; x++, i++) {
          if (!roles[i]) continue;
          const m = frameMembers[i];
          const b = buckets[m];
          b.sx += x + 0.5;
          b.sy += y + 0.5;
          b.sz += z + 0.5;
          b.cells++;
          if (!x || !roles[i - 1] || frameMembers[i - 1] !== m) {
            pushFace(b, x, y, z, 0, Boolean(x && roles[i - 1]));
          }
          if (x === nx - 1 || !roles[i + 1] || frameMembers[i + 1] !== m) {
            pushFace(b, x, y, z, 1, Boolean(x < nx - 1 && roles[i + 1]));
          }
          if (!y || !roles[i - nx] || frameMembers[i - nx] !== m) {
            pushFace(b, x, y, z, 2, Boolean(y && roles[i - nx]));
          }
          if (y === ny - 1 || !roles[i + nx] || frameMembers[i + nx] !== m) {
            pushFace(b, x, y, z, 3, Boolean(y < ny - 1 && roles[i + nx]));
          }
          if (!z || !roles[i - stride] || frameMembers[i - stride] !== m) {
            pushFace(b, x, y, z, 4, Boolean(z && roles[i - stride]));
          }
          if (z === nz - 1 || !roles[i + stride] || frameMembers[i + stride] !== m) {
            pushFace(b, x, y, z, 5, Boolean(z < nz - 1 && roles[i + stride]));
          }
        }
      }
    }
    return buckets.map(b => ({
      data: b.u8.subarray(0, b.count * 8),
      faceCount: b.count,
      centre: b.cells
        ? xform(frame.transform, [b.sx / b.cells, b.sy / b.cells, b.sz / b.cells])
        : xform(frame.transform, [nx * 0.5, ny * 0.5, nz * 0.5])
    }));
  }

  function assignColors(memberCount, adjacency) {
    const used = new Int32Array(PALETTE.length);
    const pick = new Int32Array(memberCount).fill(-1);
    for (let gid = 0; gid < memberCount; gid++) {
      const blocked = new Set();
      for (const nb of adjacency[gid]) if (pick[nb] >= 0) blocked.add(pick[nb]);
      let best = 0;
      let bestScore = Infinity;
      for (let c = 0; c < PALETTE.length; c++) {
        const score = (blocked.has(c) ? 1000 : 0) + used[c] * 17 + ((c + gid * 3) % PALETTE.length) * 0.01;
        if (score < bestScore) {
          bestScore = score;
          best = c;
        }
      }
      pick[gid] = best;
      used[best]++;
    }
    return pick;
  }

  function computeCarrierDepths(frames) {
    const depths = new Int32Array(frames.length);
    for (let fi = 0; fi < frames.length; fi++) {
      let cur = fi;
      let d = 0;
      while (cur !== 0 && d < frames.length) {
        cur = frames[cur].parent;
        d++;
      }
      depths[fi] = d;
    }
    return depths;
  }

  function build(asset, membersBytes, pinsBytes) {
    const spec = asset.entry.assembly;
    const rawFrames = spec.frames;
    const view = new DataView(pinsBytes.buffer, pinsBytes.byteOffset, pinsBytes.byteLength);
    let cursor = 0;
    const nextU16 = () => {
      const v = view.getUint16(cursor, true);
      cursor += 2;
      return v;
    };

    const members = [];
    const frames = [];
    const frameMemberSlices = [];
    const keyToGid = new Map();
    let byteOffset = 0;
    let totalLinks = 0;
    let totalSocketFrames = 0;
    let totalSockets = 0;

    for (let fi = 0; fi < rawFrames.length; fi++) {
      const rf = rawFrames[fi];
      const f = asset.frames[fi];
      const fn = f.size[0] * f.size[1] * f.size[2];
      const slice = membersBytes.subarray(byteOffset, byteOffset + fn);
      byteOffset += fn;
      frameMemberSlices.push(slice);

      const links = rf.l.map(([a, b, hold, count]) => {
        const pins = new Uint16Array(count * 4);
        for (let k = 0; k < count * 4; k++) pins[k] = nextU16();
        return { a, b, hold, pins, count };
      });
      totalLinks += links.length;

      const sockets = new Uint16Array(rf.s * 6);
      for (let k = 0; k < rf.s * 6; k++) sockets[k] = nextU16();
      if (rf.s > 0) {
        totalSocketFrames++;
        totalSockets += rf.s;
      }

      const baseGid = members.length;
      const faces = buildMemberFaces(f, slice, rf.n.length);
      const localMembers = [];
      const animParent = asset.entry.frames[fi].parent;
      for (let mi = 0; mi < rf.n.length; mi++) {
        const gid = members.length;
        const raw = rf.n[mi];
        const mObj = {
          gid,
          frameIndex: fi,
          localIndex: mi,
          parentFrame: rf.p,
          animParentFrame: animParent,
          mm: asset.entry.frames[fi].mm,
          raw,
          nodeName: "F" + String(fi).padStart(2, "0") + "_" + raw,
          label: humanizeMember(raw),
          count: rf.c[mi],
          transform: f.transform,
          faces: faces[mi].data,
          faceCount: faces[mi].faceCount,
          centre: faces[mi].centre,
          color: PALETTE[0],
          rgb: hexRgb(PALETTE[0]),
          contacts: [],
          detachOffset: [0, 0, 0],
          explodeOffset: [0, 0, 0]
        };
        members.push(mObj);
        localMembers.push(mObj);
        keyToGid.set(fi + ":" + raw, gid);
      }
      frames.push({
        index: fi,
        parent: rf.p,
        animParent,
        mm: asset.entry.frames[fi].mm,
        mountMin: rf.m,
        releaseBase: Boolean(rf.r),
        socketCount: rf.s,
        sockets,
        links,
        baseGid,
        members: localMembers
      });
    }
    if (cursor !== pinsBytes.byteLength) {
      throw Error("Несогласованные данные креплений модели");
    }

    const adjacency = Array.from({ length: members.length }, () => new Set());
    let contactSeq = 0;

    for (const fr of frames) {
      const f = asset.frames[fr.index];
      const slice = frameMemberSlices[fr.index];
      for (const link of fr.links) {
        const gidA = fr.baseGid + link.a;
        const gidB = fr.baseGid + link.b;
        adjacency[gidA].add(gidB);
        adjacency[gidB].add(gidA);
        const geom = buildLinkGeometry(link, f, slice);
        const cid = contactSeq++;
        members[gidA].contacts.push({
          id: cid,
          kind: "link",
          frameIndex: fr.index,
          parentFrameIndex: fr.index,
          selfGid: gidA,
          otherGid: gidB,
          role: "parent",
          pins: link.count,
          totalPins: link.count,
          threshold: link.hold,
          releaseBase: false,
          selfMesh: geom.meshA,
          selfTransform: f.transform,
          otherMesh: geom.meshB,
          otherTransform: f.transform,
          lines: geom.lines,
          swapLineSides: false,
          anchorCentre: geom.worldCentre
        });
        members[gidB].contacts.push({
          id: cid,
          kind: "link",
          frameIndex: fr.index,
          parentFrameIndex: fr.index,
          selfGid: gidB,
          otherGid: gidA,
          role: "child",
          pins: link.count,
          totalPins: link.count,
          threshold: link.hold,
          releaseBase: false,
          selfMesh: geom.meshB,
          selfTransform: f.transform,
          otherMesh: geom.meshA,
          otherTransform: f.transform,
          lines: geom.lines,
          swapLineSides: true,
          anchorCentre: geom.worldCentre
        });
      }
    }

    // Physical carrier frames can appear later in the array than carried frames
    // (for example frame 11 carried by frame 27), so resolve sockets only after
    // every frame slice and member offset has been indexed above.
    for (const fr of frames) {
      if (!fr.socketCount) continue;
      const pfr = frames[fr.parent];
      const pf = asset.frames[fr.parent];
      const cf = asset.frames[fr.index];
      const pSlice = frameMemberSlices[fr.parent];
      const cSlice = frameMemberSlices[fr.index];
      const [pnx, pny] = pf.size;
      const [cnx, cny] = cf.size;
      const grouped = new Map();
      for (let k = 0; k < fr.socketCount; k++) {
        const base = k * 6;
        const px = fr.sockets[base];
        const py = fr.sockets[base + 1];
        const pz = fr.sockets[base + 2];
        const qx = fr.sockets[base + 3];
        const qy = fr.sockets[base + 4];
        const qz = fr.sockets[base + 5];
        const pLocal = pSlice[(pz * pny + py) * pnx + px];
        const cLocal = cSlice[(qz * cny + qy) * cnx + qx];
        const pGid = pfr.baseGid + pLocal;
        const cGid = fr.baseGid + cLocal;
        const key = pGid + ":" + cGid;
        if (!grouped.has(key)) grouped.set(key, { pGid, cGid, pairs: [] });
        grouped.get(key).pairs.push([px, py, pz, qx, qy, qz]);
      }
      for (const grp of grouped.values()) {
        adjacency[grp.pGid].add(grp.cGid);
        adjacency[grp.cGid].add(grp.pGid);
        const geom = buildSocketGeometry(grp.pairs, pf, cf);
        const cid = contactSeq++;
        members[grp.pGid].contacts.push({
          id: cid,
          kind: "socket",
          frameIndex: fr.index,
          parentFrameIndex: fr.parent,
          selfGid: grp.pGid,
          otherGid: grp.cGid,
          role: "parent",
          pins: grp.pairs.length,
          totalPins: fr.socketCount,
          threshold: fr.mountMin,
          releaseBase: fr.releaseBase,
          selfMesh: geom.meshParent,
          selfTransform: pf.transform,
          otherMesh: geom.meshChild,
          otherTransform: cf.transform,
          lines: geom.lines,
          swapLineSides: false,
          anchorCentre: geom.worldCentre
        });
        members[grp.cGid].contacts.push({
          id: cid,
          kind: "socket",
          frameIndex: fr.index,
          parentFrameIndex: fr.parent,
          selfGid: grp.cGid,
          otherGid: grp.pGid,
          role: "child",
          pins: grp.pairs.length,
          totalPins: fr.socketCount,
          threshold: fr.mountMin,
          releaseBase: fr.releaseBase,
          selfMesh: geom.meshChild,
          selfTransform: cf.transform,
          otherMesh: geom.meshParent,
          otherTransform: pf.transform,
          lines: geom.lines,
          swapLineSides: true,
          anchorCentre: geom.worldCentre
        });
      }
    }

    const paletteIdx = assignColors(members.length, adjacency);
    for (let gid = 0; gid < members.length; gid++) {
      members[gid].color = PALETTE[paletteIdx[gid]];
      members[gid].rgb = hexRgb(members[gid].color);
    }

    const depths = computeCarrierDepths(frames);
    for (const m of members) {
      let ax = 0, ay = 0, az = 0, weight = 0;
      for (const c of m.contacts) {
        const w = Math.max(1, c.pins);
        ax += c.anchorCentre[0] * w;
        ay += c.anchorCentre[1] * w;
        az += c.anchorCentre[2] * w;
        weight += w;
      }
      let dir = weight ? vSub(m.centre, [ax / weight, ay / weight, az / weight]) : [0, 0, 0];
      if (vLen(dir) < 0.05 * asset.radius) dir = vSub(m.centre, asset.mid);
      if (vLen(dir) < 0.05 * asset.radius) dir = [0, 1, 0];
      m.detachOffset = vScale(vUnit(dir), asset.radius * 0.56);

      const radial = vSub(m.centre, asset.mid);
      if (m.gid === 0 && vLen(radial) < 0.12 * asset.radius) {
        m.explodeOffset = [0, 0, 0];
      } else {
        const ed = vLen(radial) < 0.05 * asset.radius ? [0, 1, 0] : radial;
        const factor = 0.36 + 0.12 * Math.min(depths[m.frameIndex], 3);
        m.explodeOffset = vScale(vUnit(ed), asset.radius * factor);
      }
    }

    return {
      frames,
      members,
      keyToGid,
      totalLinks,
      totalSocketFrames,
      totalSockets
    };
  }

  function colorForIndex(i) {
    const color = PALETTE[i % PALETTE.length];
    return { color, rgb: hexRgb(color) };
  }

  return { build, humanizeMember, colorForIndex };
})();

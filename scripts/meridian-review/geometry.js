"use strict";

// Decode the very same VXP2 / VXP3 owners, boundaries and rest poses used in game.
// No HTTP server, asset conversion or triangulation library required at runtime.
const Geometry = (() => {
  const EXTERIOR = 65535;
  const check = (v) => { if (!v) throw new Error("Повреждён пакет осмотра"); };
  async function unpack(base64) {
    const bytes = Uint8Array.from(atob(base64), c => c.charCodeAt(0));
    const stream = new Blob([bytes]).stream().pipeThrough(new DecompressionStream("gzip"));
    const data = new DataView(await new Response(stream).arrayBuffer());
    let pos = 0;
    function byte() { return data.getUint8(pos++); }
    function word() { pos += 2; return data.getUint16(pos - 2, true); }
    function integer() { pos += 4; return data.getUint32(pos - 4, true); }
    function label(n = byte()) {
      pos += n;
      return new TextDecoder().decode(new Uint8Array(data.buffer, pos - n, n));
    }
    function faceList(partition) {
      const start = pos, n = word();
      // Keep offsets into the compressed index lists. Only open a cut on demand.
      for (let i = 0; i < n; ++i) {
        if (partition) pos += 2;
        const count = byte() & (partition ? 255 : 127);
        check(count >= 3);
        pos += count * 2;
      }
      return start;
    }
    const version = label(4);
    check(version === "VXP2" || version === "VXP3");
    const nx = byte(), ny = byte(), nz = byte(), ng = byte(), pitch = word();
    const m = pitch * .001, plane = nx * ny;
    check([1, 2, 5, 13].includes(ng) && [100, 200].includes(pitch) && plane * nz <= 262144);
    // The orbit view reads the matched GLB material table. The film shows the in-game atlas.
    if (version === "VXP3") pos += 45;
    const groups = [], occupied = new Set();
    for (let id = 0; id < ng; id++) {
      const count = word(), cells = [], solids = [];
      const lo = [nx, ny, nz], hi = [0, 0, 0];
      for (let i = 0; i < count; i++) {
        const key = integer(), finish = byte() >> 4;
        const xyz = [key % nx, Math.floor(key / nx) % ny, Math.floor(key / plane)];
        check(key < plane * nz && !occupied.has(key));
        occupied.add(key);
        for (let a = 0; a < 3; a++) {
          lo[a] = Math.min(lo[a], xyz[a]);
          hi[a] = Math.max(hi[a], xyz[a] + 1);
        }
        cells.push({key, xyz, finish});
      }
      const ns = integer();
      for (let i = 0; i < ns; i++) {
        const tag = byte(), stamp = tag >> 4, finish = tag & 15;
        check(finish && (stamp === 0 || version === "VXP3"));
        if (stamp >= 13) check(byte() < (stamp === 15 ? 10 : 8));
        const nv = word(), points = [];
        for (let k = 0; k < nv; k++) points.push([word()/4000, word()/4000, word()/4000]);
        const original = faceList(false), n = word(), chunks = [];
        for (let k = 0; k < n; k++) {
          const owner = word();
          check(owner < count);
          chunks.push({owner, start: faceList(true)});
        }
        solids.push({finish, points, original, chunks});
      }
      const centre = hi.map((n, k) => (n + lo[k]) * m * .5);
      // The playfield locates the axle by averaging the middle row (integer cells).
      if (id && ng === 5) {
        const row = cells.filter(c => c.xyz[1] === Math.round(centre[1] / m));
        centre[0] = m * Math.floor(row.reduce((s, c) => s + c.xyz[0] + 1, 0) / row.length);
      }
      groups.push({id, lo, hi, centre, solids, cells});
    }
    const name = label(), call = label();
    check(pos === data.byteLength);
    return {nx, ny, nz, m, plane, pitch, groups, data, name, call, occupied};
  }

  class Batch {
    constructor() {
      this.array = new Float32Array(65536);
      this.end = 0;
      this.pivot = [-1, -1];
    }
    add(p, mat, wear) {
      if (this.end + 7 > this.array.length) {
        const more = new Float32Array(this.array.length * 2);
        more.set(this.array);
        this.array = more;
      }
      const a = this.array, i = this.end;
      a[i] = p[0]; a[i+1] = p[1]; a[i+2] = p[2];
      a[i+3] = mat; a[i+4] = wear;
      a[i+5] = this.pivot[0]; a[i+6] = this.pivot[1];
      this.end += 7;
    }
    tri(a, b, c, mat, wear) {
      this.add(a, mat, wear); this.add(b, mat, wear); this.add(c, mat, wear);
    }
    polygon(points, mat, depth, pitch, deform = true) {
      const a = points[0], n = points.length;
      if (deform && depth > 0) {
        const ctr = [0, 0, 0], normal = [0, 0, 0];
        for (let i = 0; i < n; i++) {
          const p = points[i], q = points[(i+1) % n];
          for (let j = 0; j < 3; j++) {
            const u = (j+1) % 3, v = (j+2) % 3;
            ctr[j] += p[j]/n;
            normal[j] += (p[u]-a[u])*(q[v]-a[v]) - (p[v]-a[v])*(q[u]-a[u]);
          }
        }
        const area = Math.hypot(...normal);
        if (area > Math.sqrt(.02) * pitch * pitch) {
          for (let k = 0; k < 3; k++) ctr[k] -= normal[k] / area * depth * .007;
          for (let i = 0; i < n; i++) this.tri(points[i], points[(i+1) % n], ctr, mat, depth);
          return;
        }
      }
      for (let i = 2; i < n; i++) this.tri(a, points[i-1], points[i], mat, depth);
    }
    result() { return this.array.subarray(0, this.end); }
  }

  function surface(batch, pack, g, state) {
    const pristine = state.every(n => n >= 0);
    const u16 = at => pack.data.getUint16(at, true);
    function faces(solid, start, sliced, depth) {
      const count = u16(start);
      let i = start + 2;
      for (let j = 0; j < count; ++j) {
        const other = sliced ? u16(i) : EXTERIOR;
        if (sliced) i += 2;
        const tag = pack.data.getUint8(i++), n = sliced ? tag : (tag & 127);
        const first = i;
        i += n * 2;
        const cap = other !== EXTERIOR;
        if ((cap && state[other] >= 0) || (pristine && !sliced && tag & 128)) continue;
        const points = [];
        for (let k = first; k < i; k += 2) points.push(solid.points[u16(k)]);
        const finish = cap && solid.finish !== 4 ? 6 : solid.finish;
        batch.polygon(points, finish, cap ? -1 : depth, pack.m);
      }
    }
    for (const s of g.solids) {
      if (s.chunks.length === 1) {
        const dent = state[s.chunks[0].owner];
        if (dent >= 0) faces(s, s.original, false, dent);
      } else if (s.chunks.every(c => state[c.owner] === 0)) {
        faces(s, s.original, false, 0);
      } else {
        for (const c of s.chunks) {
          const dent = state[c.owner];
          if (dent >= 0) faces(s, c.start, true, dent);
        }
      }
    }
  }

  const sides = [[0,4,6,2], [1,3,7,5], [0,1,5,4], [2,6,7,3], [0,2,3,1], [4,5,7,6]];
  function cubes(batch, lines, pack, g, state, showGrid) {
    const {nx, ny, nz, m, plane} = pack;
    const step = [-1, 1, -nx, nx, -plane, plane], bounds = [nx, ny, nz];
    const alive = new Uint8Array(plane * nz);
    for (let i = 0; i < g.cells.length; i++) if (state[i] >= 0) alive[g.cells[i].key] = 1;
    const seen = new Set();
    for (let i = 0; i < g.cells.length; ++i) {
      if (state[i] < 0) continue;
      const {key, xyz, finish} = g.cells[i];
      let points;
      for (let s = 0; s < 6; s++) {
        const axis = s >> 1;
        if (xyz[axis] !== ((s & 1) ? bounds[axis]-1 : 0) && alive[key + step[s]]) continue;
        if (!points) {
          points = [];
          for (let k = 0; k < 8; k++) points.push([
            m * (xyz[0] + (k & 1)), m * (xyz[1] + ((k >> 1) & 1)), m * (xyz[2] + (k >> 2))
          ]);
        }
        const side = sides[s];
        if (!showGrid) {
          // F3 keeps exact cell planes. Damage changes their colour only.
          batch.polygon(side.map(j => points[j]), finish, state[i], m, false);
          continue;
        }
        // Deduplicate shared grid edges so highlights have constant intensity.
        for (let k = 0; k < 4; k++) {
          const ia = side[k], ib = side[(k+1)%4];
          const v = ia & ib;
          const lid = xyz[0]+(v&1)+(nx+1)*(xyz[1]+((v>>1)&1)+(ny+1)*(xyz[2]+(v>>2)));
          const stamp = lid*8+(ia^ib);
          if (seen.has(stamp)) continue;
          seen.add(stamp);
          const tag = g.id ? 2 : 1;
          lines.add(points[ia], -tag, state[i]); lines.add(points[ib], -tag, state[i]);
        }
      }
    }
  }

  function build(pack, state, damage) {
    const lost = new Set(damage?.lost || []), wear = new Map();
    for (const [k, work, cost] of damage?.dents || []) wear.set(k, Math.min(1, work/cost));
    const shell = new Batch(), lines = new Batch();
    let alive = 0, total = 0, dented = 0;
    for (const g of pack.groups) {
      if (state.part === "wheel" && g.id !== 2 || state.part === "hull" && g.id !== 0) continue;
      shell.pivot = lines.pivot = g.id && pack.groups.length === 5 ? g.centre : [-1, -1];
      const values = new Float32Array(g.cells.length);
      for (let i = 0; i < g.cells.length; i++) {
        const cell = g.cells[i];
        total++;
        if (lost.has(cell.key)) values[i] = -1;
        else {
          alive++;
          if (wear.has(cell.key)) dented++;
          const axis = state.axis ?? 2;
          const depth = axis === 1 ? pack.ny - cell.xyz[1] - 1
            : axis === 0 ? pack.nx - cell.xyz[0] - 1 : cell.xyz[2];
          values[i] = depth < state.slice ? -1 : (wear.get(cell.key) || 0);
        }
      }
      if (state.mode !== "voxels") surface(shell, pack, g, values);
      if (state.mode !== "mesh") cubes(shell, lines, pack, g, values, state.mode === "grid");
    }
    return {shell: shell.result(), lines: lines.result(), total, alive, dented};
  }
  return {unpack, build};
})();

if (typeof module !== "undefined") module.exports = Geometry;

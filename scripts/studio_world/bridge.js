/* One source grid and one command log drive both the renderer and publication.
 * Terrain is resolved before supports. Rejected drops never mutate the old view. */
(function (host) {
  "use strict";
  const inNode=typeof module!=="undefined" && module.exports;
  const land=inNode ? require("./land.js") : host.StudioWorldLand;
  const sites=inNode ? require("./sites.js") : host.StudioWorldSites;

  function bytes(text) {
    const src=atob(text);
    const out=new Uint8Array(src.length);
    for (let i=0;i<src.length;++i) out[i]=src.charCodeAt(i);
    return out;
  }

  function unpack(p) {
    const mask=bytes(p.reservations);
    const n=p.cols*p.rows;
    const base=new Int32Array(n), materials=new Uint8Array(n);
    const raw=bytes(p.samples);
    if(raw.length!==2*n || mask.length!==n) throw Error("Длина данных карты не совпадает с её размерами.");
    for (let i=0;i<n;i++) {
      const m=(raw[2*i]<<8)|raw[2*i+1];
      base[i]=m>>>4;
      materials[i]=m&15;
    }
    const water=p.blocks.filter(b=>b[6]===11);
    const blocks=p.blocks.filter(b=>b[6]!==11);
    return {base,materials,protected:mask,water,blocks};
  }

  function reserve(s,p,b) {
    const [ox,oz]=p.origin, c=p.cell;
    const i=Math.max(0,Math.floor((b[0]-ox)/c));
    const j=Math.max(0,Math.floor((b[2]-oz)/c));
    const u=Math.min(p.cols,Math.ceil((b[3]-ox)/c));
    const w=Math.min(p.rows,Math.ceil((b[5]-oz)/c));
    if (u>i) for(let z=j;z<w;z++) s.protected.fill(1,z*p.cols+i,z*p.cols+u);
  }

  function resolve(p,input,commands) {
    if (!p.interpolated && commands.some(c=>c.kind==="river"||c.kind==="pond"))
      throw Error("Для водоёма нужна карта с непрерывной поверхностью.");
    const s={
      base:input.base.slice(), materials:input.materials.slice(),
      heights:new Float32Array(p.cols*p.rows), protected:input.protected.slice(),
      grass:new Uint8Array(p.cols*p.rows), water:input.water.slice(), commands
    };
    land.apply(s,p,commands);
    for(let i=input.water.length;i<s.water.length;i++) reserve(s,p,s.water[i]);
    const budget=p.blockBudget-s.water.length+input.water.length;
    const sitesHere=sites.prepare(s,{...p,blockBudget:budget},commands);
    s.previewSite=sitesHere.preview;
    s.blocks=input.blocks.concat(sitesHere.blocks);
    s.heightAt=land.sampler(s,p);
    return s;
  }

  // Preview the same half-open XZ rectangle as the native placement
  // validator. Its precise voxel collisions remain a build-time check.
  function spawnIssue(p,s,x,z) {
    const bounds=p.spawnBounds;
    if (!bounds) return ""; // older checker without a footprint
    const [a,b]=bounds;
    const l=x+a[0], t=z+a[2], r=x+b[0], u=z+b[2];
    if(l<0||t<0||r>p.size[0]||u>p.size[2]) return "Танк выходит за границу карты.";
    const level=s.heightAt(x,z);
    if(level==null||level<1) return "Под танком нет грунта.";
    const crosses=box=>box[0]<r&&box[3]>l&&box[2]<u&&box[5]>t;
    for(const box of s.water) if(box[4]>level&&crosses(box))
      return "Под частью танка вода. Выберите сухой участок.";
    for(let j=t;j<u;j++) for(let i=l;i<r;i++)
      if(s.heightAt(i,j)!==level) return "Выровняйте площадку под всем танком.";
    for(const box of s.blocks) if(crosses(box)) {
      if(box[6]===0 && box[1]<level && box[4]>=level) return "Под танком выемка.";
      if(box[6]!==0 && box[1]<level+b[1] && box[4]>level+a[1])
        return "В габаритах танка есть объект. Выберите свободную площадку.";
    }
    return "";
  }

  function start(p) {
    const canvas=document.getElementById("world");
    const input=unpack(p);
    const initial=resolve(p,input,[]);
    // Only the renderer sees the extended grid. All brush coordinates, site
    // checks, spawns and serialized commands still use the source field.
    p.heights=initial.heights;
    const layer=host.StudioReliefView.prepare(p,initial,bytes);
    const view=host.StudioWorldView.create(canvas,layer.project);
    let current=initial;
    const bridge={
      ...view,
      set(commands,check) {
        const next=commands.length ? resolve(p,input,commands) : initial;
        check?.(next);
        view.draw(layer.display(next));
        current=next;
      },
      spawnIssue(x,z) { return spawnIssue(p,current,x,z); },
      thumbnail(key) { return p.models[key]?.thumb; }
    };
    return host.StudioWorldUI.mount({canvas,bridge,project:p});
  }

  if (inNode) module.exports={unpack,resolve,spawnIssue};
  else {
    try {
      start(JSON.parse(document.getElementById("project").textContent));
    } catch(error) {
      const notice=document.createElement("div");
      notice.setAttribute("role","alert");
      notice.textContent="Не удалось показать карту. "+error.message;
      notice.style.cssText="position:fixed;left:7%;top:15%;right:7%;padding:28px;background:#1d262c;color:#fff;font:16px/1.5 system-ui;z-index:500;white-space:pre-wrap";
      document.body.append(notice);
      throw error;
    }
  }
})(typeof window==="undefined"?null:window);

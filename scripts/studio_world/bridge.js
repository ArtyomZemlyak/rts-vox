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

  function start(p) {
    const canvas=document.getElementById("world");
    const input=unpack(p);
    const initial=resolve(p,input,[]);
    p.heights=initial.heights;
    const view=host.StudioWorldView.create(canvas,p);
    const bridge={
      ...view,
      set(commands) { view.draw(commands.length ? resolve(p,input,commands) : initial); },
      thumbnail(key) { return p.models[key]?.thumb; }
    };
    return host.StudioWorldUI.mount({canvas,bridge,project:p});
  }

  if (inNode) module.exports={unpack,resolve};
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

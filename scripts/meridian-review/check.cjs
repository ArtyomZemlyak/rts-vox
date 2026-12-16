// Run against the distribution from build.py with playwright-core and an installed Edge.
const {chromium} = require("playwright-core");
const assert = require("node:assert/strict");
const {pathToFileURL, fileURLToPath} = require("node:url");
const path = require("node:path");
const fs = require("node:fs");
const root = path.resolve(process.argv[2]);
const shots = path.resolve(process.argv[3]);
const full = process.argv.includes("--full");
fs.mkdirSync(shots,{recursive:true});

(async () => {
  const browser = await chromium.launch({executablePath:process.env.BROWSER_EXE,headless:true});
  try {
    const p = await browser.newPage({viewport:{width:1472,height:960}});
    const problems = [];
    p.on("pageerror", e => problems.push(e.message));
    p.on("console", m => {
      if (m.type() === "error" || /INVALID_OPERATION|WebGL.*lost/.test(m.text())) problems.push(m.text());
    });
    p.on("request", r => {
      if (/^https?:/.test(r.url())) problems.push("External request "+r.url());
      if (r.url().startsWith("file:") && !fs.existsSync(fileURLToPath(r.url()))) problems.push(r.url());
    });
    await p.goto(pathToFileURL(path.join(root,"index.html")).href);
    const canvas = p.locator("#viewport");
    function active() { return canvas.evaluate(c => ({...c.dataset})); }
    const ready = async pitch => {
      await p.waitForFunction(k => !document.querySelector("#fallback").hidden ||
        document.querySelector("canvas").dataset.ready === k,String(pitch));
      assert.deepEqual(problems,[]);
    };
    async function interact(action) {
      const n = Number((await active()).frame);
      await action();
      await p.waitForFunction(i => Number(document.querySelector("canvas").dataset.frame)>i ||
        !document.querySelector("#fallback").hidden,n);
      assert.deepEqual(problems,[]);
      return active();
    }
    const click = async value => {
      const b = p.locator('[data-val="'+value+'"]');
      await b.click();
      await p.waitForFunction(v => {
        const c = document.querySelector("canvas");
        return c.dataset.shown?.split("/").includes(v) || !document.querySelector("#fallback").hidden;
      },value);
      assert.equal(await b.getAttribute("aria-pressed"),"true");
      return active();
    };
    const set = (key,n) => interact(()=>p.locator("#"+key).evaluate((b,v)=>{
      b.value = v;
      b.dispatchEvent(new Event("input",{bubbles:true}));
    },n));
    async function snap(name) {
      await p.screenshot({path:path.join(shots,name+".png")});
    }
    await ready(200);
    assert.equal((await active()).triangles, "17464");
    await snap("model");
    const a = await canvas.screenshot();
    const grid = await click("grid");
    assert.ok(+grid.edges>10000);
    await snap("grid");
    const voxels = await click("voxels");
    assert.equal(voxels.edges,"0");
    assert.equal(voxels.triangles,"16712");
    const b = await canvas.screenshot();
    assert.ok(!a.equals(b));
    await click("mesh");
    await click("100");
    await ready(100);
    assert.equal((await active()).triangles,"17464");
    const fine = await canvas.screenshot();
    assert.ok(a.equals(fine), "Pristine model changed with physics pitch");
    for (const pitch of [200,100]) {
      await click(String(pitch));
      await click("wheel");
      const counts = pitch === 200 ? [438,1,13,94,78] : [3502,4,61,765,668];
      for (const [i,name] of ["intact","dent","chip","breach","rim","upper"].entries()) {
        const c = await click(name);
        assert.equal(+c.lost, i<2 ? 0 : counts[i-1], c.shown+" "+JSON.stringify(c));
        const wheelDents = pitch === 200 ? [0,1,0,30,0,0] : [0,4,0,76,0,0];
        assert.equal(+c.dents,wheelDents[i]);
        if (i===4 || i===5) {
          const message = await p.locator("#feedback").innerText();
          assert.ok(message.includes(i === 4 ? "20 см" : "260 см"),message);
        }
        assert.ok(+c.triangles>200);
      }
      await click("rim");
      console.log(pitch+"mm wheel",await p.locator("#cells").innerText());
      await click("grid");
      const before = await canvas.screenshot();
      await set("spin",103);
      const after = await canvas.screenshot();
      assert.ok(!before.equals(after));
      await snap("wheel"+pitch);
      await set("spin",0);
      await click("mesh");
      await click("hull");
      assert.equal(await p.locator("#spin").isDisabled(),true);
      const lower = await active();
      assert.equal(+lower.dents, pitch===200 ? 8 : 298);
      assert.equal(+lower.lost, pitch===200 ? 1 : 0);
      const upper = await click("upper");
      assert.equal(+upper.dents,pitch===200 ? 8 : 174);
      assert.equal(+upper.lost,pitch===200 ? 18 : 98);
      await click("intact");
      const clip = await set("slice",pitch===200?14:28);
      assert.ok(+clip.triangles>100);
      await snap("slice"+pitch);
      await click("all");
      assert.equal(await p.locator("#slice").inputValue(),"0");
      assert.equal((await active()).triangles, "17464");
    }
    await click("200");
    for (const id of ["top","side","minus","plus","rest"]) {
      await interact(()=>p.locator("#"+id).click());
    }
    await interact(()=>canvas.press("ArrowUp"));
    await interact(()=>canvas.press("-"));
    const box = await canvas.boundingBox();
    await p.mouse.move(box.x+130,box.y+100);
    await p.mouse.down();
    await interact(()=>p.mouse.move(box.x+170,box.y+115));
    await p.mouse.up();
    await interact(()=>p.mouse.wheel(0,100));
    await interact(()=>p.locator("#rest").click());
    // Exercise rapid pitch reversals, ensuring the last choice owns the draw.
    await p.evaluate(()=>{ for (const n of [100,200,100,200]) document.querySelector('[data-val="'+n+'"]').click(); });
    await ready(200);
    const urls = await p.locator("a[href]:not([href^='#'])").evaluateAll(as=>as.map(a=>a.href));
    for (const s of urls) assert.ok(fs.existsSync(fileURLToPath(s)),s);
    if (full) {
      assert.equal(await p.locator("#shots img").count(),8);
      await p.locator("img").evaluateAll(images=>Promise.all(images.map(img=>{
        img.loading = "eager";
        return img.decode();
      })));
      const actual = await p.locator("#results tr").evaluateAll(trs=>trs.map(tr=>
        Array.from(tr.cells,c=>c.textContent)));
      const expected = await p.evaluate(()=>[window.DATA.metrics.cols,
        ...window.DATA.metrics.rows.map(r=>r.cells.map(String))]);
      assert.deepEqual(actual,expected);
      console.log("Timing rows",actual.length-1);
      await p.locator("#film").evaluate(async film=>{
        await film.play();
        if (!(film.duration>3)) throw Error("No film");
        film.pause();
        for (const fraction of [.45,.96,.04]) {
          const seek = new Promise((ok,fail)=>{
            film.addEventListener("seeked",ok,{once:true});
            film.addEventListener("error",fail,{once:true});
          });
          film.currentTime = film.duration * fraction;
          await seek;
          if (!film.videoWidth || !film.videoHeight) throw Error("Frame missing");
        }
      });
      await p.locator("#speed").scrollIntoViewIfNeeded();
      await snap("speed");
      await p.locator("#game").evaluate(section=>section.scrollIntoView({block:"start"}));
      await snap("film");
    }
    for (const [view,expected] of [
      ["side",["0.89557","0.93685"]], ["front",["0.93327","0.95479"]],
      ["roof",["0.95946","0.97823"]], ["rim",["0.82567","0.89715"]],
    ]) {
      await p.locator('[data-plane="'+view+'"]').click();
      const values = await p.locator(".silhouettes canvas").evaluateAll(cs=>cs.map(c=>c.dataset.iou));
      assert.deepEqual(values,expected);
    }
    await p.locator("#accuracy").evaluate(c=>c.scrollIntoView());
    await snap("accuracy");
    for (const w of [1200,1024,868,390,320]) {
      await p.setViewportSize({width:w,height:850});
      await p.evaluate(()=>window.scrollTo(0,0));
      assert.equal(await p.evaluate(()=>document.body.scrollWidth <= window.innerWidth),true,"page width "+w);
      if (w===390 || w===1024) await snap("width"+w);
    }
    assert.deepEqual(problems,[]);
    console.log("OK model, pitch identity, grid, voxel comparison, wheel loss, dents, sections, keyboard, mouse, offline, responsive"+(full?", playback and metrics":""));
  } finally { await browser.close(); }
})().catch(err=>{console.error(err); process.exitCode = 1;});

// Run the local, network-free viewer against the unpacked distribution.
const {chromium}=require("playwright-core");
const assert=require("node:assert/strict");
const {pathToFileURL,fileURLToPath}=require("node:url");
const path=require("node:path"),fs=require("node:fs");
const root=path.resolve(process.argv[2]), shots=path.resolve(process.argv[3]);
const partial=process.argv.includes("--pilot");
fs.mkdirSync(shots,{recursive:true});
(async()=>{
  const browser=await chromium.launch({executablePath:process.env.BROWSER_EXE,headless:true});
  try {
    const p=await browser.newPage({viewport:{width:1472,height:960}});
    p.setDefaultTimeout(10500);
    const errors=[];
    p.on("pageerror",e=>errors.push(e.message));
    p.on("console",m=>{ if(m.type()==="error" || /INVALID_OPERATION|WebGL.*lost/.test(m.text())) errors.push(m.text()); });
    p.on("request",r=>{if(/^https?:/.test(r.url()))errors.push(r.url());});
    const capture=async(tag,selector=null)=>{
      const options={path:path.join(shots,tag+".png")};
      if(selector)await p.locator(selector).screenshot(options);
      else await p.screenshot(options);
    };
    const click=async selector=>p.locator(selector).click();
    const drag=(id,n)=>p.locator("#"+id).evaluate((el,n)=>{
      el.value=n; el.dispatchEvent(new Event("input",{bubbles:true}));
    },n);
    const ready=async()=>{
      await p.waitForFunction(()=>document.querySelector("#loading").hidden);
      assert.equal(await p.locator("#error").isVisible(),false);
    };
    const fits=async()=>assert.equal(await p.evaluate(()=>document.documentElement.scrollWidth>window.innerWidth),false);
    await p.goto(pathToFileURL(path.join(root,"field.html")).href);
    for(const rig of ["iris","fumarole","meridian"]) {
      await click('[data-rig="'+rig+'"]');
      await ready();
      await p.waitForFunction(k=>document.querySelector("#volume").dataset.model===k,rig);
      await p.evaluate(()=>scrollTo(0,0)); await fits();
      await capture(rig);
      await p.locator("#inside").scrollIntoViewIfNeeded();
      const opening={iris:"13",fumarole:"10",meridian:"11"}[rig];
      assert.equal(await p.locator("#cut").inputValue(),opening);
      await capture(rig+"-section","#inside");
      if (!partial || await p.locator("#parts").isVisible()) {
        await click("#parts summary");
        const events=await p.locator("#event option").evaluateAll(items=>items.map(x=>x.value));
        assert.equal(events.length,rig==="meridian"?6:3);
        for(const key of events) {
          await p.locator("#event").selectOption(key);
          assert.ok(await p.locator("#piece option").count());
          if(key==="split") {
            assert.match(await p.locator("#piece option:checked").textContent(),/646/);
            assert.equal(await p.locator("#age").inputValue(),"19");
            await capture("meridian-split","#parts");
          }
          await drag("age",0);
          assert.match(await p.locator("#where").textContent(),/До отделения/);
          const file=await p.locator("#rawTrace").evaluate(el=>el.href);
          assert.ok(fs.statSync(fileURLToPath(file)).size>0);
        }
        await click("#parts summary");
      }
      assert.equal(await p.locator("#projections canvas").count(),3);
      await capture(rig+"-contours","#fit");
      for(const side of ["near","far"]){
        await click('[data-ray="'+side+'"]');
        const maps=p.locator("#projections canvas");
        assert.equal(await maps.count(),3);
        assert.equal(await p.locator("#projections strong").count(),3);
        await maps.first().focus();
        assert.match(await p.locator("#contacts").textContent(),/разница/);
        await maps.first().press("ArrowLeft");
        await maps.last().hover();
        assert.ok((await p.locator("#contacts").textContent()).startsWith(side==="near"?"Спереди":"Сзади"));
        await fits();
        await capture(rig+"-depth-"+side,"#fit");
      }
      await click('[data-ray="outline"]');
      for(const axis of [0,1,2]) {
        await click('[data-axis="'+axis+'"]');
        assert.equal(await p.locator("#cut").evaluate(el=>+el.value>0),true);
        for(const mode of ["mesh","voxels","grid"]) {
          await click('[data-mode="'+mode+'"]');
          await p.evaluate(()=>new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(r))));
          assert.equal(await p.locator("#error").isVisible(),false);
        }
      }
      await p.locator("#volume").press("ArrowLeft");
      await click("#whole");
      await click("#center");
      assert.equal(await p.locator("#cut").inputValue(),"0");
      await click("#bay");
      assert.equal(await p.locator("#cut").inputValue(),opening);
      for(const b of await p.locator("[data-paper]").all()) {
        await b.click();
        await p.locator("#sheet").evaluate(el=>el.decode());
        for (const selector of ["#prompt","#download","#pieces","#fullSheet","#binding"]) {
          const href=await p.locator(selector).evaluate(el=>el.href);
          assert.ok(fs.existsSync(fileURLToPath(href)),href);
        }
      }
      await drag("wipe",91);assert.equal(await p.locator("#rightTag").isVisible(),false);
      await click('[data-wipe="0"]');assert.equal(await p.locator("#wipe").inputValue(),"0");
      await click('[data-wipe="50"]');
      const available=await p.evaluate(k=>Object.keys(FIELD.stages).filter(id=>id.startsWith(k+"-")).map(id=>id.slice(k.length+1)),rig);
      if(!partial)assert.equal(available.length,rig==="meridian"?9:5);
      for(const stage of available){
        const id=rig+"-"+stage;
        await click('[data-stage="'+stage+'"]'); await ready();
        const n=await p.evaluate(id=>FIELD.stages[id].ticks,id);
        assert.equal(await p.locator("#transport").isVisible(),!!n);
        if(n) {
          await click("#next");
          await p.waitForFunction(()=>document.querySelector("#time").value==="1");
          await click("#speed");
          await click("#play");
          await p.waitForFunction(()=>Number(document.querySelector("#time").value)>=3);
          if(await p.locator("#play").getAttribute("aria-label")==="Пауза")await click("#play");
          await drag("time",n);
          await p.waitForFunction(()=>document.querySelector("#next").disabled);
          await click("#prev");
          await p.waitForFunction(n=>Number(document.querySelector("#time").value)===n-1,n);
          await drag("time",18);
          await p.waitForTimeout(100);
          if(stage==="hit")await capture(id,"#range .primary:first-of-type");
        }
      }
      await click('[data-stage="still"]');
      await ready();
      console.log(rig,available.length,"scenes, cut on three axes, all sources checked");
    }
    await p.setViewportSize({width:390,height:844});await p.evaluate(()=>scrollTo(0,0));
    await fits(); await capture("mobile");
    await p.setViewportSize({width:1066,height:768});await fits();await capture("small");
    await p.setViewportSize({width:320,height:680});await fits();
    assert.deepEqual(errors,[]);
  } finally { await browser.close(); }
})().catch(err=>{console.error(err);process.exitCode=1;});

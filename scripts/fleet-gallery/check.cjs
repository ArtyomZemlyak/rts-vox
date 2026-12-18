// Run with Node and Playwright's Chromium or set EDGE_EXE to a local browser.
const assert=require("node:assert/strict");
const {resolve}=require("node:path");
const {pathToFileURL}=require("node:url");
const {chromium}=require("playwright-core");

async function inspect(page, mode) {
  const result=await page.evaluate(modeName=>{
    mode(modeName);
    renderer.draw(state);
    const gl=canvas.getContext("webgl2");
    const width=canvas.width,height=canvas.height;
    const px=new Uint8Array(width*height*4);
    gl.readPixels(0,0,width,height,gl.RGBA,gl.UNSIGNED_BYTE,px);
    let opaque=0,signature=0;
    for(let i=0;i<px.length;i+=4) if(px[i+3]===255) {
      opaque++;
      signature=(Math.imul(signature,31)+px[i]+px[i+1]*5+px[i+2]*19)>>>0;
    }
    return {opaque,signature,error:gl.getError(),width:document.documentElement.scrollWidth,
            visible:!document.querySelector("#error").hidden};
  },mode);
  assert(!result.visible && result.error===0);
  assert(result.opaque>130,mode+" appears empty");
  assert(result.width<=page.viewportSize().width,"horizontal scroll");
  return result.signature;
}

async function main(){
  const args=process.argv.slice(2);
  const partial=args.includes("--partial");
  const target=args.find(a=>!a.startsWith("-"));
  assert(target,"expected HTML path argument");
  const url=pathToFileURL(resolve(target)).href;
  const browser=await chromium.launch({executablePath:process.env.EDGE_EXE||undefined,
    headless:true,args:["--use-angle=swiftshader","--enable-unsafe-swiftshader"]});
  const failures=[];
  try {
    const page=await browser.newPage({viewport:{width:1010,height:695}});
    page.on("pageerror",e=>failures.push(e.message));
    page.on("console",m=>{if(m.type()==="error")failures.push(m.text())});
    page.on("request",req=>{if(req.url()!==url)failures.push(req.url())});
    await page.goto(url);
    await page.waitForFunction(()=>document.querySelector("#busy").hidden);
    assert.deepEqual(failures,[]);

    const meta=await page.evaluate(()=>{
      const probe=window.__FLEET_PROBE__;
      return {
        hasProbe:Boolean(probe),
        isFoundry:probe.isFoundry(),
        hasAttachments:probe.hasAttachments(),
        count:probe.count(),
        kinds:probe.kinds()
      };
    });
    assert(meta.hasProbe,"probe API missing");
    const rows=await page.locator("nav button").count();
    assert.equal(rows,meta.count);
    if(!partial) assert.equal(rows,31,"expected full 31-model fleet");
    else assert(rows>=1,"expected at least one model in partial build");

    if(!meta.isFoundry) {
      await page.locator("#find").fill("ирис");
      assert.equal(await page.locator("nav button").count(),1);
      await page.locator("nav button").click();
      await page.waitForFunction(()=>location.hash==="#Iris");
      await page.locator("#find").fill("");
      let joints=0;
      for(let i=0;i<rows;i++){
        await page.evaluate(async i=>{
          await load(i);
          if(asset.entry!==catalogue[i])throw Error("wrong item "+i);
          state.cut=100;
        },i);
        const model=await inspect(page,"model");
        const cells=await inspect(page,"cells");
        assert.notEqual(model,cells,"3D equals cell capture "+i);
        if(i<3) {
          const roles=await inspect(page,"roles");
          assert.notEqual(cells,roles);
          await page.locator("[data-mode=model]").click();
          await page.locator("[data-team=red]").click();
          assert.notEqual(model,await inspect(page,"model"),"uniform team colour "+i);
          await page.locator("[data-team=blue]").click();
          await page.locator("#level").fill("80");
          assert.notEqual(model,await inspect(page,"model"),"rig does not separate "+i);
          const picker=page.locator("#joint");
          const count=await picker.locator("option").count()-1;
          assert.equal(count,[5,13,2][i]);
          for(let j=0;j<count;j++){
            await picker.selectOption(String(j));
            assert.match(await page.locator("#metrics").textContent(),/Деталей в узле [1-9]/);
            const apart=await inspect(page,"model");
            await page.locator("#level").fill("0");
            assert.notEqual(apart,await inspect(page,"model"),"joint "+j+" did not separate");
            joints++;
          }
          await picker.selectOption("-1");
          assert.equal(model,await inspect(page,"model"),"reassembly "+i);
        }else{
          await page.locator("[data-mode=model]").click();
          assert.equal(await page.locator("#joint").isVisible(),false);
        }
      }
      assert.equal(joints,20);
      for (const width of [320,425,736,980]){
        await page.setViewportSize({width,height:780});
        if(width<800)await page.locator("#compact").selectOption("1");
        else await page.locator('nav button[data-index="1"]').click();
        await page.waitForFunction(()=>location.hash==="#Iris");
        await inspect(page,"model");
        await page.locator("#joint").selectOption("11");
        for(const m of ["model","cells","roles"])await inspect(page,m);
        for(const axis of [0,1,2]){
          await page.locator('[data-axis="'+axis+'"]').click();
          await page.locator("#level").fill("62");
          await inspect(page,"roles");
        }
      }
      assert.deepEqual(failures,[]);
      console.log("31 GLBs and physical grids, team paint, 20 joint breaks, reassembly, spread, cuts and 4 layouts OK");
      return;
    }

    const searchSample=await page.evaluate(()=>{
      const idx=Math.min(1,catalogue.length-1);
      return {idx,kind:catalogue[idx].kind,name:catalogue[idx].name};
    });
    await page.locator("#find").fill(searchSample.kind);
    assert(await page.locator("nav button").count()>=1);
    await page.locator('nav button[data-index="'+searchSample.idx+'"]').click();
    await page.waitForFunction(k=>location.hash==="#"+k,searchSample.kind);
    await page.locator("#find").fill("");

    let checkedMembers=0, checkedContacts=0, checkedCarriers=0;
    for(let i=0;i<rows;i++){
      const sum=await page.evaluate(async i=>{
        await load(i);
        if(asset.entry!==catalogue[i])throw Error("wrong item "+i);
        state.cut=100;
        window.__FLEET_PROBE__.setToggle("parts",false);
        window.__FLEET_PROBE__.setToggle("pins",true);
        window.__FLEET_PROBE__.setToggle("xray",true);
        return window.__FLEET_PROBE__.summary();
      },i);
      assert(sum && sum.foundry,"foundry flag missing for "+i);
      assert(sum.nodeCount>=sum.frameCount,"nodes fewer than frames for "+sum.kind);
      for(const node of sum.nodes) {
        assert.match(node.name,/^F\d{2,}_.+$/);
        assert(node.frame>=0 && node.frame<sum.frameCount,"invalid node frame "+node.name);
      }

      const modelSig=await inspect(page,"model");
      const cellsSig=await inspect(page,"cells");
      const rolesSig=await inspect(page,"roles");
      assert.notEqual(modelSig,cellsSig,"3D equals cell capture "+sum.kind);
      assert.notEqual(cellsSig,rolesSig,"cells equals roles "+sum.kind);

      await page.locator("[data-mode=model]").click();
      await page.locator("[data-toggle=parts]").click();
      const partsSig=await inspect(page,"model");
      assert.notEqual(modelSig,partsSig,"parts toggle did not change 3D shading "+sum.kind);
      await page.locator("[data-toggle=parts]").click();

      if(sum.nodeCount>1) {
        await page.locator("#level").fill("75");
        const explodedSig=await inspect(page,"model");
        assert.notEqual(modelSig,explodedSig,"explode did not move foundry nodes "+sum.kind);
        await page.locator("#level").fill("0");
      }

      if(sum.assembly) {
        checkedMembers+=sum.assembly.memberCount;
        checkedCarriers+=sum.assembly.carrierDiffers.length;
        const jointsVoxSig=await inspect(page,"joints");
        assert.notEqual(jointsVoxSig,cellsSig,"joints mode equals cells "+sum.kind);
        await page.locator("[data-toggle=parts]").click();
        const jointsGlbSig=await inspect(page,"joints");
        assert.notEqual(jointsVoxSig,jointsGlbSig,"joints GLB toggle did not switch geometry "+sum.kind);
        await page.locator("[data-toggle=parts]").click();

        const pick=sum.assembly.members.find(m=>m.contactCount>0) || sum.assembly.members[0];
        if(pick) {
          await page.evaluate(gid=>window.__FLEET_PROBE__.selectMember(gid),pick.gid);
          const selSig=await inspect(page,"joints");
          if(pick.contactCount>0) {
            checkedContacts+=pick.contactCount;
            await page.evaluate(()=>window.__FLEET_PROBE__.selectContact(0));
            await inspect(page,"joints");
            await page.locator("[data-toggle=pins]").click();
            const noPinsSig=await inspect(page,"joints");
            assert.notEqual(selSig,noPinsSig,"pins toggle had no effect "+sum.kind);
            await page.locator("[data-toggle=pins]").click();
            await page.locator("[data-toggle=xray]").click();
            await inspect(page,"joints");
            await page.locator("[data-toggle=xray]").click();
          }
          if(sum.assembly.memberCount>1) {
            await page.locator("#isolate").click();
            const isoSig=await inspect(page,"joints");
            assert.notEqual(selSig,isoSig,"isolate had no effect "+sum.kind);
            await page.locator("#isolate").click();
            await page.locator("#level").fill("70");
            const detSig=await inspect(page,"joints");
            assert.notEqual(selSig,detSig,"detach did not move member "+sum.kind);
            await page.locator("#level").fill("0");
          }
          await page.evaluate(()=>window.__FLEET_PROBE__.selectMember(-1));
        }
      }
    }

    const baseSig=await inspect(page,"model");
    await page.evaluate(()=>window.__FLEET_PROBE__.setPan(1.2,0.5,0));
    const pannedSig=await inspect(page,"model");
    assert.notEqual(baseSig,pannedSig,"pan did not shift camera");
    await page.locator("#reset").click();
    assert.equal(baseSig,await inspect(page,"model"),"reset did not clear pan");

    const layoutIdx=Math.min(1,rows-1);
    const layoutKind=meta.kinds[layoutIdx];
    for(const width of [320,425,736,980]) {
      await page.setViewportSize({width,height:780});
      if(width<800) await page.locator("#compact").selectOption(String(layoutIdx));
      else await page.locator('nav button[data-index="'+layoutIdx+'"]').click();
      await page.waitForFunction(k=>location.hash==="#"+k,layoutKind);
      for(const m of meta.hasAttachments?["model","cells","roles","joints"]:["model","cells","roles"]) {
        await inspect(page,m);
      }
      for(const axis of [0,1,2]) {
        await page.locator("[data-mode=roles]").click();
        await page.locator('[data-axis="'+axis+'"]').click();
        await page.locator("#level").fill("62");
        await inspect(page,"roles");
      }
    }
    assert.deepEqual(failures,[]);
    console.log(
      `${rows} Foundry models, ${checkedMembers} members, ${checkedContacts} sampled contacts, ` +
      `${checkedCarriers} non-animation carriers, 3 toggles, pan/zoom/cuts and 4 layouts OK`
    );
  }finally{await browser.close()}
}
main().catch(e=>{console.error(e);process.exitCode=1});

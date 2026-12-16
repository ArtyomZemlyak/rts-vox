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
  const url=pathToFileURL(resolve(process.argv[2])).href;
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
    const rows=await page.locator("nav button").count();
    assert.equal(rows,31);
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
  }finally{await browser.close()}
}
main().catch(e=>{console.error(e);process.exitCode=1});

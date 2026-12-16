const {chromium}=require('playwright'),assert=require('node:assert/strict');
const {pathToFileURL}=require('node:url');
(async()=>{
 const browser=await chromium.launch({executablePath:process.env.BROWSER_EXE,headless:true});
 try {
 const p=await browser.newPage({viewport:{width:1540,height:1010},deviceScaleFactor:1});
 p.setDefaultTimeout(7500);
 const errors=[];p.on('pageerror',e=>{errors.push(e.message);console.error(e.message)});
 await p.goto(pathToFileURL('docs/voxel-studio/rooms.html').href);
 const settled=()=>p.evaluate(()=>new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(()=>r(true)))));
 for(const k of ['atlas','link','spire','lyra'])for(const t of ['b','c']){
   await p.click('[data-key='+k+']');await p.click('[data-tag='+t+']');
   await p.waitForFunction(([k,t])=>subject===k&&tag===t,[k,t]);
   await p.click('#reset');await settled();
   const snap=async key=>{await settled();await p.screenshot({path:'out/era/rooms/'+k+t+'-'+key+'.png',fullPage:true})};
   const counts=await p.evaluate(()=>air.map((m,i)=>[m.visible,bundles[m.key].closed,canvases[i].out.some(x=>x)]));
   assert.ok(counts.every(([a,b,c])=>a===b&&c));
   await snap('air');
   await p.click('[data-mode=delta]');await settled();
   assert.ok(await p.evaluate(()=>extra.every((m,i)=>m.visible===air[i].count-air[0].count)));
   await p.click('[data-mode=solid]');await settled();
   assert.ok(await p.evaluate(()=>all.every((m,i)=>m.visible===m.count&&canvases[i].out.every((x,j)=>Boolean(x)===Boolean(canvases[0].out[j])))));
   await p.click('[data-axis="1"]');await snap('section');
   assert.ok(await p.evaluate(()=>models.every(m=>m.visible>0&&m.visible<m.count)));
   await p.evaluate(()=>Promise.all($$('.sheet img').map(i=>i.decode())));
   await p.locator('.sheet').nth(3).click();assert.ok(await p.isVisible('dialog'));await p.keyboard.press('Escape');
   console.log(k+t,'OK');
 }
 await p.setViewportSize({width:393,height:860});
 assert.equal(await p.evaluate(()=>document.documentElement.scrollWidth),393);
 assert.deepEqual(errors,[]);
 }finally{await browser.close()}
})().catch(err=>{console.error(err.stack.slice(0,420));process.exitCode=1});

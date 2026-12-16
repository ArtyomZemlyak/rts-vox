const {chromium}=require('playwright'),assert=require('node:assert/strict');
const {pathToFileURL}=require('node:url');
(async()=>{
 const browser=await chromium.launch({executablePath:process.env.BROWSER_EXE,headless:true});
 try {
 const p=await browser.newPage({viewport:{width:1540,height:910},deviceScaleFactor:1});
 p.setDefaultTimeout(7500);
 const errors=[];p.on('pageerror',e=>{errors.push(e.message);console.error(e.message)});
 await p.goto(pathToFileURL('docs/voxel-studio/era.html').href);
 const settled=()=>p.evaluate(()=>new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(()=>r(true)))));
 for(const k of ['lyra','atlas','spire','link']){
 if(k!=='lyra'){await Promise.all([p.waitForEvent('load'),p.click('[data-key='+k+']')])}
 await p.waitForSelector('#original[data-ready=true]');await settled();
 assert.equal(await p.evaluate(()=>selected),k);
 const snap=async key=>{await settled();await p.screenshot({path:'out/era/'+k+'-'+key+'.png'})};
 await snap('compare');
 const data=await p.evaluate(()=>models.map((m,i)=>[m.visible,m.detail,canvases[i].out.filter(x=>x).length]));
 assert.equal(data[0][2],data[2][2]);assert.ok(data.every(v=>v[2]>50000));
 await p.click('[data-mode="diff"]');await snap('diff');
 console.log(k,await p.locator('#overlap').innerText());
 // The reference camera is estimated. Vary both angles together for the
 // whole triple, preserving a common width, without picking the best fit.
 const sweep=await p.evaluate(()=>{
   const {width:w,height:h}=orig,series=[];
   for(const dy of [-5,0,5])for(const dp of [-5,0,5]){
     const [goal,...masks]=outlineMasks({...rest,yaw:rest.yaw+dy*Math.PI/180,pitch:rest.pitch+dp*Math.PI/180});
     for(const a of [goal,...masks])for(let i=0;i<a.length;i++){
       if(a[i]&&(i<w||i>=a.length-w||i%w===0||i%w===w-1))throw Error('clipped mask');
     }
     if(!masks[0].every((v,i)=>v===masks[2][i]))throw Error('hybrid changes exterior');
     series.push(masks.slice(0,2).map(mask=>{
       let both=0,all=0;
       for(let i=0;i<mask.length;i++){both+=mask[i]&goal[i];all+=mask[i]|goal[i]}
       return +(100*both/all).toFixed(2);
     }));
   }
   return series;
 });
 console.log(k,'camera sweep A/C vs B', JSON.stringify(sweep));
 await p.click('[data-mode="model"]');
 await p.click('#air');await snap('air');
 assert.ok(await p.evaluate(()=>cavities.every((m,i)=>m.visible===bundles[m.key].closed&&canvases[i].out.some(x=>x))));
 assert.ok(await p.isDisabled('#paint'));
 await p.click('[data-axis="1"]');await settled();
 assert.ok(await p.evaluate(()=>cavities.every(m=>m.visible<m.count)));
 await p.click('#reset');await settled();
 assert.ok(await p.evaluate(()=>!airOnly&&models.every(m=>m.visible===m.count)));
 await p.click('[data-axis="2"]');await snap('section');
 assert.ok(await p.evaluate(()=>models.every(m=>m.visible<m.count*.75)));
 await p.click('#slopes');await snap('slopes');
 await p.click('#reset');
 if(k==='link'){
   await p.focus('#joint');await p.keyboard.press('End');await snap('bend');
   assert.ok(await p.evaluate(()=>models.every(m=>m.parts[1].axes[0][2]>.3)));
   await p.keyboard.press('Home');await settled();
   assert.ok(await p.evaluate(()=>models.every(m=>m.parts[1].axes[0][2]<-.3)));
   await p.click('#reset');
 }
 await p.focus('.unit');await p.keyboard.press('ArrowLeft');await settled();
 assert.ok(await p.evaluate(()=>yaw<rest.yaw-.09));
 for(let mode of (k==='spire'?['damage','live']:['damage','drive','live'])){
   await p.click('[data-mode="'+mode+'"]');await p.evaluate(()=>Promise.all($$('.shot').map(i=>i.decode())));
   await p.click('.shot');assert.ok(await p.isVisible('dialog'));await p.keyboard.press('Escape');
 }
 await snap('native');
 await p.click('[data-mode="model"]'); await p.click('.sheet');await p.keyboard.press('Escape');
 await p.click('#native');await p.keyboard.press('Escape');
 }
 await p.setViewportSize({width:393,height:860});
 assert.equal(await p.evaluate(()=>document.documentElement.scrollWidth),393);
 assert.deepEqual(errors,[]);
 }finally{await browser.close()}
})().catch(err=>{console.error(err.message.slice(0,350));process.exitCode=1});

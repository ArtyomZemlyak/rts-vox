const {chromium}=require('playwright'),assert=require('node:assert/strict');
const {pathToFileURL}=require('node:url');
(async()=>{
 const browser=await chromium.launch({executablePath:process.env.BROWSER_EXE,headless:true});
 try {
 const p=await browser.newPage({viewport:{width:1630,height:940},deviceScaleFactor:1});
 p.setDefaultTimeout(7500);
 const errors=[];p.on('pageerror',e=>{errors.push(e.message);console.error(e.message)});
 await p.goto(pathToFileURL('docs/voxel-studio/projection.html').href);
 const settled=()=>p.evaluate(()=>new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(()=>r(true)))));
 for(const k of ['lyra','atlas','spire','link']){
 if(k!=='lyra'){await Promise.all([p.waitForEvent('load'),p.click('[data-key='+k+']')])}
 await p.waitForSelector('#original[data-ready=true]');await settled();
 assert.equal(await p.evaluate(()=>selected),k);
 const snap=async key=>{await settled();await p.screenshot({path:'out/era/projection/'+k+'-'+key+'.png'})};
 for(const selector of ['#native','#after']){
    await p.click(selector);await p.evaluate(()=>document.querySelector('#zoomed img').decode());
    assert.ok(await p.isVisible('dialog'));await p.keyboard.press('Escape');
 }
 await snap('compare');await p.click('#clay');await snap('clay');await p.click('[data-mode=diff]');await snap('diff');
 const sweep=await p.evaluate(()=>{
 const series=[];
 for(const dy of [-5,0,5])for(const dp of [-5,0,5]){
 const [goal,...ms]=outlineMasks({...rest,yaw:rest.yaw+dy*Math.PI/180,pitch:rest.pitch+dp*Math.PI/180});
 series.push(ms.map(mask=>{
 let both=0,all=0;
 for(let i=0;i<mask.length;i++){both+=mask[i]&goal[i];all+=mask[i]|goal[i]}
 return +(100*both/all).toFixed(2);
 }));
 }
 return series;
 });
 assert.equal(sweep[0].length,5);
 console.log(k,'main',sweep[4].join(' '),'mean',sweep[0].map((_,i)=>(sweep.reduce((s,v)=>s+v[i],0)/9).toFixed(2)).join(' '));
 require('node:fs').writeFileSync('out/era/projection/'+k+'-iou.json',JSON.stringify(sweep));
 await p.click('[data-mode=model]');await p.click('#air');await settled();
 assert.ok(await p.evaluate(()=>cavities.every(m=>m.visible===m.count)));
 await p.click('#reset');await p.click('[data-axis="2"]');await snap('section');
 assert.ok(await p.evaluate(()=>models.every(m=>m.visible<m.count*.75)));
 }
 await p.setViewportSize({width:393,height:860});
 assert.equal(await p.evaluate(()=>document.documentElement.scrollWidth),393);
 assert.deepEqual(errors,[]);
 }finally{await browser.close()}
})().catch(err=>{console.error(err.stack.slice(0,420));process.exitCode=1});

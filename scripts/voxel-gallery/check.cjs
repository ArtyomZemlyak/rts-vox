// Run after build.py with Node and Playwright, optionally set BROWSER_EXE.
const {chromium}=require('playwright');
const assert=require('node:assert/strict');
const path=require('node:path');
const url=require('node:url');
(async()=>{
  const browser=await chromium.launch({executablePath:process.env.BROWSER_EXE,headless:true,args:['--disable-gpu']});
  try {
    const p=await browser.newPage({viewport:{width:1366,height:768}});
    p.setDefaultTimeout(4500);
    const errors=[];
    p.on('pageerror',err=>errors.push(err.message));
    p.on('request',req=>{if(/^https?:/.test(req.url()))errors.push(req.url())});
    await p.goto(url.pathToFileURL(path.resolve(__dirname,'../../docs/voxel-studio/atlas.html')).href);
    // Compare the visible area of the common wall against the integral of
    // the positive height difference, including opposite wedges crossing.
    assert.equal(await p.evaluate(()=>{
      const plane=(c,x,z)=>[1,.5,x,1-x,z,1-z][c];
      let checked=0;
      for(const axis of [0,2])for(const side of [0,1]){
        for(let a=0;a<6;a++)for(let b=0;b<6;b++){
          if(!a&&!b)continue; // b=0 denotes air. Ordinary cube-to-air faces skip cutFace.
          const span=t=>axis===0?plane(a,1-side,t)-(b?plane(b,side,t):0):
            plane(a,t,1-side)-(b?plane(b,t,side):0);
          const l=span(0),r=span(1);
          const area=l*r<0?Math.max(l,r)**2/(2*Math.abs(l-r)):Math.max(0,(l+r)/2);
          const v=new Float32Array(12);
          cutFace(v,0,axis,side,a,b);
          const point=i=>[0,1,2].map(k=>v[3*i+k]+(k===axis?1-side:k===(axis+1)%3?i&1:i>>1));
          const u=2-axis;
          const tri=(p,q,r)=>Math.abs((q[u]-p[u])*(r[1]-p[1])-(q[1]-p[1])*(r[u]-p[u]))/2;
          const got=tri(point(0),point(1),point(2))+tri(point(1),point(2),point(3));
          if(Math.abs(got-area)>1e-6)throw Error('wrong wall '+[axis,side,a,b,area,got]);
          checked++;
        }
      }
      return checked;
    }),140);
    // A +X wall above a slab exposes the upper half of the source tile.
    // Inspect the actual rasterizer's UVs at both ends of that band.
    assert.deepEqual(await p.evaluate(()=>{
      const pts=new Float32Array(20);
      const canvas={width:0,height:0};
      const fit={vertices:new Float32Array(12),clipped:true};
      cutFace(fit.vertices,0,0,0,0,1);
      const axes=[[0,0,1],[1,0,0],[0,-1,0]];
      skew(canvas,fit,0,pts,0,0,0,axes,1,0,1,0x1234,180,axes);
      return [0,1,2,3].map(i=>[pts[5*i+3],pts[5*i+4]]);
    }),[[.5,0],[1,0],[.5,1],[1,1]]);
    await p.click('#model-solstice');
    await p.waitForFunction(()=>volume.key==='solstice-d-v-l');
    assert.deepEqual(await p.evaluate(()=>{
      const s=bundles[volume.key];
      return [s.depthRemoved,s.widthRemoved,s.sectionRemoved,s.removed];
    }),[4337,1862,644,5084]);
    await p.click('#depth');
    assert.equal(await p.evaluate(()=>bundles[volume.key].depthRemoved),0);
    await p.click('#depth');
    await p.click('#sources');
    assert.deepEqual(await p.locator('#sheets button').allTextContents(),
      ['Виды и разрез','Глубина','Ширина','Цветные слои','Ракурс ИИ','В игре','Разрушение','Остов']);
    await p.keyboard.press('Escape');
    await p.click('#lengthwise');
    assert.ok(await p.evaluate(()=>axis===2 && volume.visible>0 && volume.visible<volume.count));
    await p.click('#home');
    await p.click('#model-orchard');
    await p.waitForFunction(()=>item.key==='orchard');
    const [download]=await Promise.all([p.waitForEvent('download'),p.click('#save')]);
    assert.equal(download.suggestedFilename(),'orchard.ron');
    const fs=require('node:fs');
    assert.deepEqual(fs.readFileSync(await download.path()),fs.readFileSync(path.resolve(__dirname,'../../out/gallery/example.ron')));
    const visited=new Set();
    const keys=await p.evaluate(()=>Object.keys(bundles));
    const models=await p.evaluate(()=>catalog.map(c=>c.key));
    const check=async key=>{
      const stats=await p.evaluate(async()=>{
        await new Promise(requestAnimationFrame);
        return [volume.key,volume.count,volume.visible,view.out.some(Boolean),view.out.length];
      });
      assert.equal(stats[0],key);
      assert.equal(stats[1],stats[2]);
      assert.ok(stats[1]>0&&stats[3]&&stats[4]>1000);
      visited.add(key);
    };
    for(const key of models){
      await p.click('#model-'+key);
      await p.waitForFunction(k=>item.key===k,key);
      await p.click('#sources');
      if(['kite','loom','tide'].includes(key)){
        const clips=['В игре','Движение',...(key==='tide'?['Ступень']:[]),'Разрушение','Кадр','Остов'];
        assert.deepEqual((await p.locator('#sheets button').allTextContents()).slice(-clips.length),clips);
        assert.ok(await p.evaluate(k=>{
          const src=bundles[k+'-d-v-l'];
          const model=readStudioScene(atob(src.scene));
          return model.count===src.count && model.parts[0].mm===src.parts[0].mm &&
            model.parts[0].cuts===src.parts[0].cuts && model.cells===src.cells;
        },key),'scene round trip '+key);
      }
      await p.evaluate(async()=>{
        for(const b of buttons('sheets')){
          b.click();
          if($('motion').hidden)await $('image').decode();
          else {
            const v=$('motion');
            await new Promise((ok,fail)=>{
              if(v.readyState>=2)ok();
              else {v.onloadeddata=ok;v.onerror=()=>fail(Error('motion playback failed'))}
            });
            if(!v.videoWidth)throw Error('empty capture');
          }
        }
      });
      if(key==='tide'){
        await p.locator('#sheets button').getByText('Ступень',{exact:true}).click();
        await p.waitForFunction(()=>$('motion').readyState>=2);
        await p.click('#speeds button:first-child');
        await p.click('#chapters button:nth-child(2)');
        await p.waitForFunction(()=>$('motion').currentTime>=3.3 && $('motion').playbackRate===.25);
        await p.click('#chapters button:last-child');
        await p.waitForFunction(()=>$('motion').currentTime>=11);
        await p.click('#sheets button:first-child');
        assert.equal(await p.isVisible('#playback'),false);
      }
      await p.keyboard.press('Escape');
      if(keys.includes(key+'-l')){
        for(const v of [false,true])for(const [d,l] of [[false,false],[false,true],[true,true],[true,false]]){
          await p.setChecked('#voids',v);
          await p.setChecked('#depth',d);await p.setChecked('#layers',l);
          assert.equal(await p.isVisible('#save'),d&&v&&l);
          await check(key+(d?'-d':'')+(v?'-v':'')+(l?'-l':''));
        }
        await p.click('#highlight');
        assert.equal(await p.getAttribute('#highlight','aria-pressed'),'true');
        await p.click('#highlight');
        await p.click('#lengthwise');
        await p.click('#findAir');
        assert.ok(await p.evaluate(()=>layers.checked && voids.checked && only.checked));
        const cutY=await p.inputValue('#cut');
        await p.click('#layers');
        await p.click('#findAir');
        assert.equal(await p.inputValue('#cut'),cutY);
        const hollow=await p.evaluate(()=>volume.visible);
        await p.click('#voids');
        assert.ok(await p.evaluate(()=>volume.visible)>hollow);
        await p.click('#only');
        await p.click('#planes button:nth-child(2)');
        assert.ok(await p.evaluate(()=>volume.visible>0&&volume.visible<volume.count));
        await p.click('#home');
      }else{
        await check(key);

      }
      assert.ok(await p.evaluate(async()=>{
        await new Promise(requestAnimationFrame);
        const before=view.out.slice(),n=volume.visible;
        const shaped=volume.parts.some(p=>!!p.shapes);
        if($('slopes').parentElement.hidden===shaped)return false;
        $('slopes').click();await new Promise(requestAnimationFrame);
        const changed=view.out.some((v,i)=>v!==before[i]);
        $('slopes').click();await new Promise(requestAnimationFrame);
        return changed===shaped&&n===volume.visible&&view.out.every((v,i)=>v===before[i]);
      }),key+' facets');
      await p.click('#inside');
      assert.ok(await p.evaluate(()=>volume.visible>0&&volume.visible<volume.count),key);
      await p.click('#only');
      assert.ok(await p.evaluate(()=>volume.visible<volume.count),key);
    }
    assert.deepEqual(visited,new Set(keys));
    await p.click('#home');
    const box=await p.locator('#view').boundingBox();
    await p.mouse.move(box.x+120,box.y+120);await p.mouse.down();
    await p.mouse.move(box.x+175,box.y+96);await p.mouse.up();await p.mouse.wheel(0,-120);
    await p.waitForFunction(()=>pose.yaw!==initial.yaw&&pose.zoom>1);
    await p.click('#home');
    assert.ok(await p.evaluate(()=>pose.yaw===initial.yaw&&pose.zoom===1));
    const scene=path.resolve(__dirname,'../../out/gallery/example.ron');
    {
      await p.setInputFiles('#file',scene);
      await p.waitForFunction(()=>item.key==='local');
      assert.ok(await p.evaluate(()=>{
        const built=bundles['orchard-d-v-l'], local=bundles.local;
        return local.count===built.count && volume.visible===built.count &&
          local.parts[0].cuts===built.parts[0].cuts && local.cells===built.cells &&
          local.paint===built.paint;
      }),'local import differs from embedded copy');
    }
    assert.ok(await p.evaluate(()=>{
      const src=atob(bundles['solstice-d-v-l'].scene);
      const built=readStudioScene(src);
      const spaced=readStudioScene(src.replace('cuts:', 'cuts :\n  ').replace('micro:', 'micro : '));
      const repeated='(unit_bodies:{0:(size:(1,1,1),core_size:1,voxels:Some("61"),micro:"00000011110000011111")})';
      const malformed=[repeated,src.replace('cuts:', 'cuts:"",cuts:'),src.replace('core_size:2','core_size:0'),
        src.replace('cuts:', 'cell_mm:Some(150),cuts:'),src.replace('cuts:"','cuts:" ')];
      return built.parts[0].cuts.length===1156*6 && built.parts[0].cuts===spaced.parts[0].cuts &&
        spaced.paint===built.paint && malformed.every(text=>{
          try{readStudioScene(text);return false}catch{return true}
        });
    }),'local RON must keep all cuts and reject malformed fields');
    await p.fill('#search','Киль');
    assert.equal(await p.locator('#list button:visible').count(),4);
    await p.click('#guideLink');await p.click('#steps button');
    await p.click('#close');await p.click('a[href="#orchard/inside"]');
    await p.waitForFunction(()=>item.key==='orchard'&&volume.visible<volume.count);
    await p.evaluate(()=>{location.hash='tide/course'});
    await p.waitForFunction(()=>$('modal').open && $('motion').readyState>=2 && buttons('chapters').length===3);
    for(const w of [1366,1024,850,390,320]){
      await p.setViewportSize({width:w,height:820});
      assert.ok(await p.evaluate(()=>document.body.scrollWidth<=innerWidth),'layout '+w);
      assert.ok(await p.evaluate(()=>$('modal').scrollWidth<=$('modal').clientWidth),'video layout '+w);
    }
    assert.deepEqual(errors,[]);
    console.log(models.length+' models, '+visited.size+' variants, all sources, cuts, navigation and responsive layout passed');
  }finally{await browser.close()}
})();

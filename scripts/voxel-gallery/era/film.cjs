// Export the same decoded cells and half-space cuts as the interactive viewer.
// Requires Playwright, a local Chromium browser and FFmpeg.
const {chromium}=require('playwright');
const {pathToFileURL}=require('node:url');
const path=require('node:path');
const fs=require('node:fs');
const {execFileSync}=require('node:child_process');
const root=path.resolve(__dirname,'../../..');
const out=path.join(root,'out/era');
const tmp=path.join(out,'frames');
const fps=24;
async function main(){
  fs.mkdirSync(tmp,{recursive:true});
  const browser=await chromium.launch({executablePath:process.env.BROWSER_EXE,headless:true});
  try {
    const page=await browser.newPage({viewport:{width:1600,height:900}});
    const keys=['lyra','atlas','spire','link'];
    for(const [index,name] of keys.entries()){
    if(!index)await page.goto(pathToFileURL(path.join(root,'docs/voxel-studio/era.html')).href);
    else await Promise.all([page.waitForEvent('load'),page.click('[data-key='+name+']')]);
    await page.waitForSelector('#original[data-ready=true]');
    await page.evaluate(()=>{
      const video=document.createElement('canvas');
      video.width=1600;video.height=622;
      const v=video.getContext('2d',{alpha:false});
      const ink='#f7f3e8',accent='#ffab67',quiet='#a2b3be';
      function text(s,x,y,font,color=ink){
        v.font=font+' "Segoe UI",sans-serif';
        v.fillStyle=color;
        v.fillText(s,x,y);
      }
      const ease=t=>.5-.5*Math.cos(Math.PI*clamp(t,0,1));
      window.still=t=>{
        // Explicit sample times give identical poses at every export rate.
        const spin=ease((t-.5)/3.5);
        const inside=ease((t-4)/.75)-ease((t-5.8)/.8);
        yaw=rest.yaw+spin*2*Math.PI-.24*inside;
        pitch=rest.pitch-.08*inside+.1*Math.sin(spin*Math.PI*2);
        if(t>=4){
          $('#cut').value=Math.round(99-inside*49);
          slice(inside>.01?2:-1);
        }
        if(selected==='link'){
          $('#joint').value=Math.round(20*Math.sin(t*2*Math.PI/3)*Math.min(t,1)*clamp(4-t,0,1));steer()
        }
        draw();
        v.fillStyle='#101519';v.fillRect(0,0,1600,622);
        text(info[0],32,60,'bold 44px');
        text(info[1],292,58,'26px',quiet);
        text(inside>.01?'Продольный разрез':'Внешний вид',1280,56,'bold 26px',accent);
        [orig,...canvases].forEach((canvas,i)=>{
          const x=22+i*392;
          v.fillStyle='#192127';v.beginPath();v.roundRect(x,92,380,486,15);v.fill();
          text(['◎','A','B','C'][i],x+20,139,'bold 26px',i?accent:quiet);
          text(['Референс','Агент','Из проекций','Гибрид'][i],x+62,139,'bold 28px');
          v.fillStyle='#131b21';v.fillRect(x,162,380,338);
          for(let a=14;a<380;a+=16)for(let b=170;b<500;b+=16){v.fillStyle='#344149';v.fillRect(x+a,b,1,1)}
          v.drawImage(canvas,x,169,380,322);
          text(['Рисунок ImageGen','Вся модель кодом','Объём из рисунков','Форма агента и рисунки'][i],x+17,546,'23px',quiet);
        });
        v.fillStyle='#303940';v.fillRect(23,599,1555,3);
        v.fillStyle=accent;v.fillRect(23,599,1555*t/7,3);
        return video.toDataURL('image/png').split(',')[1];
      };
    });
    for(let i=0;i<7*fps;i++){
      const frame=await page.evaluate(t=>window.still(t),i/fps);
      fs.writeFileSync(path.join(tmp,String(index*7*fps+i).padStart(3,'0')+'.png'),Buffer.from(frame,'base64'));
    }
    }
  }finally{await browser.close()}
  function encode(name,options){
    execFileSync('ffmpeg',['-hide_banner','-v','error','-y','-threads','2','-filter_threads','2',
      '-filter_complex_threads','2','-framerate',String(fps),'-i',path.join(tmp,'%03d.png'),
      '-frames:v',String(fps*28),...options,'-threads','2',path.join(out,'era.'+name)]);
  }
  encode('mp4',['-pix_fmt','yuv420p','-crf','16','-movflags','+faststart','-c:v','libx264']);
  encode('gif',['-filter_complex','fps=10,scale=960:-2:flags=lanczos,split[a][b];[a]palettegen=stats_mode=diff[p];[b][p]paletteuse=dither=bayer:bayer_scale=4','-loop','0']);
}
main().catch(e=>{console.error(e.message.slice(0,340));process.exitCode=1});

const $=id=>document.getElementById(id);
const catalog=[
  ['kite','Чиж','Полигон','Т1 · Колёса','Лёгкий курьер с сигнальным парусом. Четыре вращающихся колеса.'],
  ['loom','Орхидея','Полигон','Т2 · Шагоход','Теплица на четырёх ногах. Внутри купола спрятан сад.'],
  ['tide','Прилив','Полигон','Т3 · Гибрид','Приливная станция. Едет по ровной земле и перешагивает уступы. В «Исходниках» есть заезд «Ступень».'],
  ['solstice','Солнцеворот','Полигон','Нейросеть','Мобильная солнечная кузница. Арка, кристалл и внутренние каналы собраны по четырём листам ImageGen.'],
  ['orchard','Оранжерея','Полигон','Нейросеть','Передвижной сад кристаллов. Виды от Nano Banana, глубина и слои от ImageGen.'],
  ['kintsugi','Кинцуги','Полигон','Нейросеть','Мобильная мастерская с керамическими панелями и золотыми швами.'],
  ['observatory','Обсерватория','Полигон','Нейросеть','Звёздная обсерватория с витражным куполом.'],
  ['KupelT4','Купель','Игра','Т4','Передвижная литейная мастерская. Восстанавливает соседние машины.'],
  ['PryahaT4','Пряха','Игра','Т4','Вырабатывает энергию, когда союзные машины выстраиваются по обе стороны.'],
  ['Crawler','Наутилус','Игра','Краулер','Добывающая машина. Физический корпус повторяет стенки и пустоты галерей.'],
  ['Tank','Танк Т1','Игра','Т1','Обновлённая окраска корпуса и подвижных частей.'],
  ['Strider','Страйдер','Игра','Т1','Шагоход с отдельными сегментами ног.'],
  ['Spider','Паук','Игра','Т2','Многосоставная ходовая часть в исходной позе.'],
  ['TurretT1','Купол','Игра','Т1','Турель первого уровня с единым физическим и видимым корпусом.',true],
  ['TurretT2','Скат','Игра','Т2','Турель второго уровня. В разрезе видны внутренние ярусы.',true,'TurretT1'],
  ...['I','II','III','IV'].map((n,i)=>['KilFactoryT'+(i+1),'Киль '+n,'Игра','Т'+(i+1),'Завод танков. Уровень '+(i+1)+' из 4, площадка 32 × 24 м.',true,'kil']),
  ['stvor','Створ','Полигон','Т3','Экспериментальная машина на четырёх гусеницах.'],
  ['eclipse','Затмение','Полигон','Станция','Приливная обсерватория с кольцевым корпусом.',true],
  ['veer','Веер','Полигон','Разведка','Гусеничный разведчик из сцены Radial.'],
  ['relay','Ретранслятор','Полигон','Станция','Радиальная станция связи из сцены Radial.',true]
].map(([key,name,type,tag,desc,building,source])=>({key,name,type,tag,desc,building,source:source||key,ai:!!bundles[key].iou}));
const view=$('view'),cut=$('cut'),only=$('only'),depth=$('depth'),layers=$('layers'),voids=$('voids'),slopes=$('slopes'),ink=$('ink');
const initial={yaw:.77,pitch:.48,zoom:1,px:0,py:0};
let pose={...initial},item,volume,whole,axis=1,spin=false,dirty=false,filter=0;
const fmt=n=>n.toLocaleString('ru-RU');
const buttons=id=>Array.from($(id).querySelectorAll('button'));
function mark(id,index){
  buttons(id).forEach((el,i)=>{
    el.classList.toggle('on',i===index);
    el.setAttribute('aria-pressed',String(i===index));
  });
}
function group(id,action){
  buttons(id).forEach((b,i)=>b.onclick=()=>{mark(id,i);action(i)});
}
function refresh(){
  if(dirty)return;
  dirty=true;
  requestAnimationFrame(()=>{
    dirty=false;
    const r=Math.min(devicePixelRatio,1.6,1750/Math.max(1,view.clientWidth,view.clientHeight));
    const w=Math.round(view.clientWidth*r),h=Math.round(view.clientHeight*r);
    if(!volume||!w||!h||$('viewer').hidden)return;
    if(view.width!==w||view.height!==h){view.width=w;view.height=h}
    render(view,volume,{...pose,paint:ink.checked,highlight:$('highlight').classList.contains('on'),slopes:slopes.checked,zoom:pose.zoom*(w/h<1.2 ? .74 : .81),fr:frame(whole,camera(pose.yaw,pose.pitch))});
  });
}
function slice(rebuild=true){
  if(rebuild)surfaces(volume,axis,cut.value/cut.max,only.checked);
  $('percent').value=cut.value+' / '+cut.max;
  $('counts').textContent=fmt(volume.visible)+' из '+fmt(volume.count)+' вокселей';
  $('dims').textContent=volume.extent.join(' × ')+'   ·   '+volume.mm+' мм   ·   частей '+volume.parts.length;
  $('empty').hidden=volume.visible>0;
  $('planes').hidden=!item.ai;
  mark('planes',axis===1?[1,3,5,7].findIndex(x=>Math.floor(x*cut.max/8)+1===Number(cut.value)):-1);
  $('inside').textContent=cut.value===cut.max&&!only.checked?'Заглянуть внутрь':'Целая модель';
  refresh();
}
function showVariant(reset=false){
  const key=item.key+(item.ai?(depth.checked?'-d':'')+(voids.checked?'-v':'')+(layers.checked?'-l':''):'');
  const ratio=reset?1:cut.value/cut.max;
  volume=decode(key);
  surfaces(volume);
  whole={...volume,parts:volume.parts.map(p=>({...p}))};
  cut.max=volume.extent[axis];cut.value=Math.round(ratio*cut.max);
  const src=bundles[key];
  $('save').hidden=!src.scene;
  $('lengthwise').hidden=!item.ai&&item.key!=='local';
  ink.parentElement.hidden=!volume.detail;
  const shaped=volume.parts.some(p=>!!p.shapes);
  $('highlight').hidden=!shaped;
  if(reset||!shaped)setHighlight(false);
  slopes.parentElement.lastChild.textContent=shaped?'Форма ячеек':'Скосы';
  $('note').dataset.normal=item.ai?
    'Полублоки — '+src.shapes.slabs+' · Клинья — '+src.shapes.wedges+' · Убрано ячеек по глубине — '+fmt(src.depthRemoved)+
    (src.widthRemoved?' · По ширине — '+fmt(src.widthRemoved):'')+' · По разрезу — '+fmt(src.sectionRemoved)+
    ' · По планам пустот — '+fmt(src.removed)+' · Перекрашено — '+fmt(src.changed):
    'Общая сетка модели и физики · Граней с деталями 2×2 — '+fmt(volume.detail);
  setHighlight($('highlight').classList.contains('on'));
  slice(cut.value!==cut.max||only.checked);
}
function setSpin(value){
  if(value===spin)return;
  spin=value;$('spin').classList.toggle('on',spin);$('spin').setAttribute('aria-pressed',String(spin));
  if(!spin)return;
  mark('angles',-1);
  let t=performance.now();
  function turn(now){
    if(!spin)return;
    pose.yaw+=Math.min(now-t,90)*.00048;t=now;
    refresh();requestAnimationFrame(turn);
  }
  requestAnimationFrame(turn);
}
function reset(){
  setSpin(false);pose={...initial};mark('angles',0);
  axis=1;mark('axis',axis);only.checked=false;cut.max=volume.extent[1];cut.value=cut.max;slice();
}
function select(model,inside){
  const change=item!==model;
  item=model;
  $('sources').hidden=item.key==='local';
  $('status').textContent=(item.type+'   /   '+item.tag).toUpperCase();
  $('title').textContent=item.name;$('subtitle').textContent=item.desc;
  for(const c of [depth,layers])c.parentElement.hidden=!item.ai;
  voids.parentElement.hidden=$('findAir').hidden=!item.ai;
  if(change){
    only.checked=false;axis=1;pose={...initial};
    mark('axis',1);mark('angles',0);setSpin(false);
    showVariant(true);
  }
  mark('list',catalog.indexOf(item));
  const el=$('model-'+item.key);
  if(el.hidden){$('search').value='';filter=0;mark('filter',0);filterList()}
  el.scrollIntoView({block:'nearest',inline:'nearest'});
  if(inside){
    reset();cut.value=Math.ceil(+cut.max*.52);slice();
  }
  refresh();
}
function filterList(){
  const q=$('search').value.trim().toLowerCase().replace(/t([1-4])/g,'т$1');
  let n=0;
  for(const c of catalog){
    const show=(!filter||(filter===3?c.building:c.type===(filter===1?'Игра':'Полигон')))&&
      [c.name,c.key,c.tag,c.desc].join(' ').toLowerCase().includes(q);
    $('model-'+c.key).hidden=!show;
    if(show)n++;
  }
  $('counter').textContent=n+' / '+catalog.length;
  $('nothing').hidden=n!==0;
}
function route(){
  const [key,mode]=location.hash.slice(1).split('/');
  if($('modal').open)$('modal').close();
  const guide=key==='guide';
  $('viewer').hidden=guide;$('guide').hidden=!guide;
  $('guideLink').classList.toggle('on',guide);$('viewerLink').classList.toggle('on',!guide);
  if(guide)setSpin(false);
  else {
    select(catalog.find(c=>c.key===key)||item||catalog[0],mode==='inside');
    if(item.ai&&['course','motion','collapse'].includes(mode)&&images[item.key+'-'+mode]){
      const entries=sourceList(item);
      sheets(item.name,entries,entries.findIndex(([id])=>id===item.key+'-'+mode));
    }else if(mode==='section'&&item.ai){
      $('lengthwise').click();
    }else if(mode==='inside'&&item.ai&&!layers.checked){
      layers.checked=true;showVariant();
    }else if(key===item.key&&!mode&&cut.value!==cut.max)reset();
  }
  window.scrollTo(0,0);
}
function thumbs(i=0){
  if(i>=catalog.length)return;
  const c=catalog[i],el=$('model-'+c.key).querySelector('canvas'),m=decode(c.key);
  surfaces(m);render(el,m,{...initial,zoom:.9});
  el.buf=el.depth=el.out=null;
  requestAnimationFrame(()=>thumbs(i+1));
}
function rowFor(c){
  const el=document.createElement('button');el.id='model-'+c.key;
  el.innerHTML='<canvas width="164" height="120"></canvas><span><small></small></span>';
  el.querySelector('span').prepend(c.name);
  el.querySelector('small').textContent=c.type+' · '+c.tag;
  el.onclick=()=>{location.hash=c.key};
  $('list').append(el);
}
for(const c of catalog)rowFor(c);
// Read one image-unit export locally. Only numeric data is decoded. No RON
// expression, file reference or identifier becomes executable page content.
function readStudioScene(text){
  // Restrict parsing to the one exported unit. Do not silently drop a
  // spaced/invalid field or borrow material or cut data from another unit.
  const body=/\bunit_bodies\s*:\s*\{([^{}]*)\}/.exec(text);
  if(!body||text.match(/\bunit_bodies\s*:/g).length!==1)
    throw Error('Нужен scene.ron с одним растровым корпусом.');
  const fields=body[1].replace(/"[^"]*"|\s+/g,part=>part[0]==='"'?part:'');
  const m=/^\d+:\(size:\((\d+),(\d+),(\d+)\),core_size:([1-8]),voxels:Some\("([0-9a-f]+)"\)(?:,micro:"([0-9a-f]*)")?(?:,cuts:"([0-9a-f]*)")?(?:,fuel:Some\(\(\d+,\d+,\d+\)\))?(?:,cell_mm:Some\((100|200)\))?(?:,mobility:Some\((Wheels|Walk|Hybrid)\))?,?\),?$/.exec(fields);
  if(!m)throw Error('Нужен экспорт image-unit с одним корректным корпусом.');
  const size=m.slice(1,4).map(Number),n=size.reduce((a,b)=>a*b);
  if(!size.every(s=>s>0&&s<=128)||n>262144||m[5].length!==n*2)throw Error('Неверные размеры сетки.');
  const src=m[5],cells=[],paint=[];
  let count=0;
  for(let i=0;i<n;i++){
    const c=parseInt(src.slice(i*2,i*2+2),16),v=c>>4;
    if(c&&(!v||v>14||!(c&15)||(c&15)>5))throw Error('Неизвестный материал.');
    if(v)count++;
    const j=cells.length;
    if(j&&cells[j-1]===v&&cells[j-2]<255)cells[j-2]++;
    else cells.push(1,v);
  }
  if(!count)throw Error('Пустой корпус.');
  const [nx,ny]=size;
  function records(name,length,value=''){
    if(value.length>n*length||value.length%length||/[^0-9a-f]/.test(value))throw Error('Ошибка данных '+name);
    let last=-1;
    for(let i=0;i<value.length;i+=length){
      const pos=parseInt(value.slice(i,i+5),16),side=parseInt(value[i+5],16);
      if(pos<=last||pos>=n||src[2*pos]==='0'||side>5)throw Error('Неверная координата '+name);
      last=pos;
      if(name==='cuts'){
        if(!side||src[2*pos+1]!=='1'||(Math.floor(pos/nx)%ny+1<ny&&src[2*(pos+nx)]!=='0'))throw Error('Неверная форма ячейки.');
      }else{
        const colors=value.slice(i+6,i+10).split('').map(v=>parseInt(v,16));
        if(colors.some(v=>!v||v>14))throw Error('Неверный цвет грани.');
        const order=[[2,0,3,1],[0,2,1,3],[2,3,0,1]][side>>1];
        paint.push(0,pos%nx,Math.floor(pos/nx)%ny,Math.floor(pos/(nx*ny)),side,...order.map(k=>colors[k]));
      }
    }
    return value;
  }
  const cuts=records('cuts',6,m[7]);
  records('micro',10,m[6]);
  const mm=Number(m[8]||100);
  const parts=[{size,mm,cuts,origin:[0,0,0],axes:[[1,0,0],[0,1,0],[0,0,1]]}];
  function packed(data){
    let out='';
    for(let i=0;i<data.length;i+=8192)out+=String.fromCharCode(...data.slice(i,i+8192));
    return btoa(out);
  }
  return {parts,count,cells:packed(cells),paint:packed(paint)};
}
$('open').onclick=()=>$('file').click();
$('file').onchange=async e=>{
  const file=e.target.files[0];if(!file)return;
  try{
    if(file.size>5*1024*1024)throw Error('Превышен размер файла 5 МБ.');
    const model=readStudioScene(await file.text());
    const key='local';
    const c={key,name:file.name.slice(0,40),tag:'Свой файл',type:'Полигон',
      desc:'Открыт локальный экспорт. Число ячеек с заданной формой — '+(model.parts[0].cuts.length/6)+'.'};
    bundles[key]=model;
    if(catalog.at(-1).key===key){catalog.pop();$('model-local').remove()}
    const i=catalog.length;
    catalog.push(c);rowFor(c);filterList();thumbs(i);
    if(location.hash==='#local')select(c,false);
    else location.hash=key;
  }catch(error){alert(error.message)}
  finally{e.target.value=''}
};
$('list').insertAdjacentHTML('beforeend','<div id="nothing" hidden>Нет подходящих моделей</div>');
$('search').oninput=filterList;
group('filter',i=>{filter=i;filterList()});
group('axis',i=>{
  axis=i;const ratio=cut.value/cut.max;
  cut.max=volume.extent[axis];cut.value=Math.round(ratio*cut.max);slice();
});
group('planes',i=>{
  axis=1;mark('axis',axis);cut.max=volume.extent[axis];
  cut.value=1+Math.floor((2*i+1)*cut.max/8);
  slice();
});
cut.oninput=only.onchange=()=>slice();
depth.onchange=layers.onchange=voids.onchange=()=>showVariant();
$('save').onclick=()=>{
  const data=bundles[volume.key].scene;
  if(!data)return;
  const url=URL.createObjectURL(new Blob([bytes(data)],{type:'application/octet-stream'}));
  const link=document.createElement('a');
  link.href=url;link.download=item.key+'.ron';
  link.click();
  setTimeout(()=>URL.revokeObjectURL(url),30000);
};
function setHighlight(on){
  const btn=$('highlight');
  btn.classList.toggle('on',on);
  btn.setAttribute('aria-pressed',String(on));
  btn.textContent=on?'Вернуть материалы':'Показать формы цветом';
  if(on)slopes.checked=true;
  $('note').textContent=on?'Голубой — полублок · Жёлтый — клин · Серый — куб':$('note').dataset.normal||'';
  refresh();
}
$('highlight').onclick=()=>setHighlight(!$('highlight').classList.contains('on'));
ink.onchange=slopes.onchange=()=>setHighlight(false);
$('findAir').onclick=()=>{
  // Compare the two variants at the current depth and paint settings.
  const key=item.key+(depth.checked?'-d':''),paint=layers.checked?'-l':'';
  const full=decode(key+paint).parts[0],hollow=decode(key+'-v'+paint).parts[0];
  const [nx,ny]=full.size,n=new Uint32Array(ny);
  for(let i=0;i<full.data.length;i++)
    if(full.data[i]&&!hollow.data[i])n[Math.floor(i/nx)%ny]++;
  voids.checked=true;axis=1;mark('axis',1);only.checked=true;
  showVariant(true);
  cut.value=1+n.indexOf(Math.max(...n));
  pose.zoom=1;buttons('angles')[1].click();slice();
};
$('lengthwise').onclick=()=>{
  setSpin(false);setHighlight(false);
  if(item.ai){
    layers.checked=voids.checked=true;
    showVariant(true);
  }
  axis=2;mark('axis',axis);only.checked=false;
  cut.max=volume.extent[axis];cut.value=Math.floor(cut.max/2)+1;
  pose={...initial,yaw:.31,pitch:.16,zoom:1.04};mark('angles',-1);
  slice();
};
$('inside').onclick=()=>{
  const wholeView=cut.value===cut.max&&!only.checked;
  only.checked=false;cut.value=wholeView?Math.ceil(cut.max*.52):cut.max;slice();
};
$('home').onclick=reset;
$('spin').onclick=()=>setSpin(!spin);
$('full').hidden=!document.fullscreenEnabled;
$('full').onclick=()=>document.fullscreenElement?document.exitFullscreen():$('studio').requestFullscreen();
group('angles',i=>{
  setSpin(false);
  const a=Math.PI/2;
  [pose.yaw,pose.pitch]=[[initial.yaw,initial.pitch],[0,a],[a,0],[0,0]][i];
  pose.px=pose.py=0;
  refresh();
});
function zoom(k){
  pose.zoom=clamp(pose.zoom*k,.35,6);refresh();
}
$('plus').onclick=()=>zoom(1.2);
$('minus').onclick=()=>zoom(1/1.2);
view.onwheel=e=>{e.preventDefault();zoom(Math.exp(-clamp(e.deltaY,-150,150)*.0015))};
view.oncontextmenu=e=>e.preventDefault();
const fingers=new Map();
function distance(){
  const [a,b]=fingers.values();
  return Math.max(1,Math.hypot(a.clientX-b.clientX,a.clientY-b.clientY));
}
view.onpointerdown=e=>{
  fingers.set(e.pointerId,e);view.setPointerCapture(e.pointerId);setSpin(false);
};
view.onlostpointercapture=view.onpointercancel=view.onpointerup=e=>fingers.delete(e.pointerId);
view.onpointermove=e=>{
  const last=fingers.get(e.pointerId);if(!last)return;
  const multi=fingers.size===2,d=multi?distance():0;
  fingers.set(e.pointerId,e);
  if(multi){zoom(distance()/d);return}
  const dx=e.clientX-last.clientX,dy=e.clientY-last.clientY;
  if(e.buttons===2||e.shiftKey){
    pose.px+=dx/view.clientWidth;pose.py+=dy/view.clientHeight;
  }else{
    pose.yaw-=dx*.009;pose.pitch=clamp(pose.pitch+dy*.009,-Math.PI/2,Math.PI/2);mark('angles',-1);
  }
  refresh();
};
view.onkeydown=e=>{
  if(!['ArrowLeft','ArrowRight','ArrowUp','ArrowDown'].includes(e.key))return;
  e.preventDefault();setSpin(false);mark('angles',-1);
  pose.yaw+=.15*((e.key==='ArrowLeft')-(e.key==='ArrowRight'));
  pose.pitch=clamp(pose.pitch+.15*((e.key==='ArrowUp')-(e.key==='ArrowDown')),-Math.PI/2,Math.PI/2);refresh();
};
function sheets(title,entries,selected=0){
  setSpin(false);
  $('caption').textContent=title;
  $('sheets').replaceChildren();
  for(const [,label] of entries){
    const b=document.createElement('button');b.textContent=label;$('sheets').append(b);
  }
  group('sheets',i=>{
    const src=images[entries[i][0]],video=$('motion');
    const movie=src.startsWith('data:video/');
    video.pause();
    video.ontimeupdate=null;
    $('playback').hidden=!movie;
    $('chapters').replaceChildren();
    video.hidden=!movie;
    $('image').hidden=movie;
    if(movie){
      const times=images[entries[i][0]+'-chapters']||[];
      for(const [t,name] of times){
        const button=document.createElement('button');
        button.textContent=t.toFixed(1).replace('.',',')+' с · '+name;
        $('chapters').append(button);
      }
      group('chapters',j=>{
        video.currentTime=times[j][0];
        video.play().catch(()=>{});
      });
      if(times.length){
        video.ontimeupdate=()=>mark('chapters',times.findLastIndex(([t])=>video.currentTime>=t));
        mark('chapters',0);
      }
      const speeds=[.25,.5,1];
      group('speeds',j=>{video.playbackRate=speeds[j]});
      mark('speeds',2);
      video.src=src;
      video.playbackRate=1;
      video.play().catch(()=>{});
    }else{
      $('image').alt=entries[i][1];$('image').src=src;
    }
  });
  buttons('sheets')[selected].click();$('modal').showModal();
}
$('modal').onclose=()=>{if(!$('modal').open)$('motion').pause()};
$('close').onclick=()=>$('modal').close();
$('modal').onclick=e=>{if(e.target===$('modal'))$('modal').close()};
function drawings(key){
  return [[key,'Виды и разрез'],[key+'-depth','Глубина'],[key+'-cuts','Цветные слои']];
}
function sourceList({key,source,ai}){
  if(ai){
    const sheets=drawings(key);
    if(images[key+'-width'])sheets.splice(2,0,[key+'-width','Ширина']);
    if(images[key+'-oblique'])sheets.push([key+'-oblique','Ракурс ИИ']);
    if(images[key+'-native'])sheets.push([key+'-native','В игре']);
    if(images[key+'-motion'])sheets.push([key+'-motion','Движение']);
    if(images[key+'-course'])sheets.push([key+'-course','Ступень']);
    const collapse=images[key+'-collapse'];
    if(collapse)sheets.push([key+'-collapse','Разрушение']);
    if(images[key+'-break'])sheets.push([key+'-break',collapse?'Кадр':'Разрушение']);
    if(images[key+'-wreck'])sheets.push([key+'-wreck','Остов']);
    return sheets;
  }
  if(key==='KupelT4')return [[source,'Эскиз'],['guide','Сетка'],['art','Окраска']];
  const id=source==='kil'?source:key;
  if(images[id+'-art']){
    const list=[[source,'Эскиз'],[id+'-guide','Сетка'],[id+'-art','Окраска']];
    if(images[id+'-cuts'])list.push([id+'-cuts','Планы пустот']);
    return list;
  }
  if(images[id+'-parts'])return [[source,'Корпус'],[id+'-parts','Сегменты'],[id+'-panels','Панели']];
  if(images[id+'-depth'])return [[source,'Проекции'],[id+'-depth','Глубина']];
  return [[source,'Материал студии']];
}
$('sources').onclick=()=>sheets(item.name,sourceList(item));
function examples(id,entries){
  entries.forEach(([key,title,desc],i)=>{
    const b=document.createElement('button');
    b.innerHTML='<img loading="lazy" alt="'+title+'" src="'+images[key]+'"><strong>'+title+' ↗</strong><span>'+desc+'</span>';
    b.onclick=()=>sheets('Материалы студии',entries,i);
    $(id).append(b);
  });
}
examples('steps',[
  ['orchard','01  Виды и разрез','Сверху, сбоку и спереди виден силуэт. Оставляем только те кубики, которые попали во все три контура. Четвёртый рисунок подсказывает, где оставить пустоты.'],
  ['orchard-depth','02  Глубина','Светлые и тёмные участки подсказывают рельеф. Убираем тонкий слой там, где согласны соседние точки. Проверяем силуэты и связность.'],
  ['orchard-cuts','03  Внутренние цвета','Нейросеть рисует срезы на высотах 12,5%, 37,5%, 62,5% и 87,5%. Цвет задаёт материал. Чёрные области вдали от границ дают настоящие пустоты, если их поддерживают соседние точки.']
]);
examples('old',[['guide','Сетка «Купели»','Форма и положение каждой детали уже известны.'],['art','Окрашенный лист','Краска ложится на видимые грани по той же сетке.']]);
examples('world',[['kil','Завод «Киль»','Эскиз завода, который можно сравнить с игровыми моделями.'],['map','Каменец','Панорама карты площадью один квадратный километр.']]);
filterList();route();
window.onhashchange=route;
new ResizeObserver(refresh).observe(view);
requestAnimationFrame(()=>thumbs());

"""Plot three native movement trials produced by sim-cli damage_fixture.

    python scripts/damage_report.py OPEN BLAST ANNIHILATION --out routes.html

These are observations of a fixed experiment. Never infer collision masks or
terrain connectivity from the presentation. No network, fonts or graphics
dependencies are needed for the report.
"""
import argparse
import csv
import hashlib
import json
from pathlib import Path


def check(ok, message):
    if not ok:
        raise ValueError(message)


def table(file):
    with file.open(encoding="utf-8", newline="") as stream:
        return list(csv.DictReader(stream))


def patches(root, end, samples):
    """Validate all 49,152 columns, including overlaps with the wide transects."""
    with (root / "surface.csv").open(newline="", encoding="utf-8") as file:
        reader = csv.reader(file)
        check(next(reader) == ["tick", "z_dm", *map(str, range(5336, 5464))], "wrong X grid")
        levels = []
        for tick in (0, 1, end):
            plane = []
            for z in range(3856, 3984):
                cells = next(reader, [])
                check(len(cells) == 130, "missing or incomplete patch row")
                t, row, *surface = map(int, cells)
                check((t, row, len(surface)) == (tick, z, 128), "wrong surface extent")
                for i, h in enumerate(surface):
                    check(120 < h < 439, "clipped sample")
                    check(samples.get((tick, 5336 + i, z), h) == h, "surface disagrees with transect")
                plane.extend(surface)
            levels.append(plane)
        check(next(reader, None) is None, "unexpected ground sample")
    return levels


def load_trial(root, key):
    note = [s.split() for s in (root / "verified.txt").read_text().splitlines()]
    check([s[0] for s in note if s] == ["case", "rate", "start", "frame", "final"], "unverified trial")
    check([len(row) for row in note] == [2, 2, 2, 3, 3], "malformed receipt")
    check(note[0][1].lower() == key and note[1][1] == "20", f"wrong case or tick rate in {root}")
    start, terminal = int(note[3][1]), int(note[4][1])
    check((start, terminal) == (45, 365), f"expected --drive for {key}")
    hashes = [part[-1] for part in note[2:]]
    for value in hashes:
        check(len(value) == 16 and all(d in "0123456789abcdef" for d in value), "bad hash")
    ticks = table(root / "ticks.csv")
    check([int(t["tick"]) for t in ticks] == list(range(terminal + 1)), "missing or unordered tick")
    track = []
    for t in ticks[start:]:
        def metres(field):
            return round(int(t[field]) / (10 * 2**32), 5)

        x, y, z = [metres(a + "_q32") for a in "xyz"]
        track.append([x, y, z, metres("speed_q32"), int(t["partial"]), int(t["searching"]),
                      int(bool(t["destination_dm"]))])
    check(track[0][0] == 540 and track[0][2] == 359, "wrong origin")
    check(ticks[start + 1]["destination_dm"] == "5400/3990", "wrong destination")
    radius = int(ticks[start]["arrival_dm"]) / 10
    check(radius > 0, "missing arrival radius")
    heights = {}
    for pt in table(root / "ground.csv"):
        coord = tuple(int(pt[k]) for k in ("tick", "x_dm", "z_dm"))
        check(coord not in heights, "duplicate sample")
        heights[coord] = int(pt["surface_dm"])
    check(len(heights) == 938, "incomplete ground survey")
    before, after = [[[heights[t, 5400 + dx, z] for dx in [-55, -35, -16, 0, 16, 35, 55]]
                      for z in range(3810, 4141, 5)] for t in (0, start)]
    with (root / "start.bin").open("rb") as stream:
        snapshot = hashlib.sha256()
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            snapshot.update(block)
    return dict(name=key, trace=track, radius=radius, hashes=hashes, snapshot=snapshot.hexdigest(),
                before=before, after=after, grid=patches(root, start, heights))


def report(dirs):
    runs = [load_trial(path, key) for path, key in zip(dirs, ["open", "blast", "annihilation"])]
    check(all(case["before"] == runs[0]["before"] for case in runs), "different starting terrain")
    check(all(case["radius"] == runs[0]["radius"] for case in runs), "inconsistent arrival radius")
    check(runs[0]["before"] == runs[0]["after"], "ground changed in the open control")
    control = runs[0]["grid"][0]
    for run in runs:
        first, *levels = run.pop("grid")
        check(first == control, "unequal native ground in controls")
        run["maps"] = [[a - b for a, b in zip(control, values)] for values in levels]
    check(not any(any(g) for g in runs[0].pop("maps")), "unstable open control")
    return PAGE.replace("DATA_HERE", json.dumps(runs, separators=(",", ":")))


PAGE = r'''<!doctype html>
<html lang="ru"><head>
<meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<title>Полигон • Что осталось на дороге</title>
<style>
:root{color-scheme:dark;--base:#0e1517;--line:#354245;--text:#edefe9;--soft:#aab8b8;--gold:#ffbf69;--font:'Cascadia Mono',Consolas,monospace}
*{box-sizing:border-box}
body{margin:0;background:var(--base);color:var(--text);font:16px/1.5 'Segoe UI',system-ui,sans-serif}
main{width:min(94%,1420px);margin:auto;padding:20px 0}
header,footer,.row,.key,.ctrl,.timebox,nav{display:flex;align-items:center;gap:14px;flex-wrap:wrap}
header,.row,.ctrl,footer{justify-content:space-between}
header{border-bottom:1px solid var(--line);padding-bottom:18px}
header .key{font-weight:600;letter-spacing:.04em}
header .key svg{height:28px;color:var(--gold)}
h1,h2,p{margin:0}
h1{font-size:clamp(28px,3vw,46px);letter-spacing:-.03em;line-height:1.13}
h2{font-size:20px;font-weight:600;line-height:1.2}
p{color:var(--soft);max-width:84ch}
.title{padding:27px 0;align-items:flex-end}
.title p{margin-top:8px}
.meta,th,small{font:12px/1.6 var(--font);color:var(--soft);text-transform:uppercase;letter-spacing:.065em}
button{color:var(--text);border:1px solid #495859;background:transparent;font:inherit;cursor:pointer;line-height:1.32;padding:7px 12px;border-radius:4px}
button[aria-pressed=true]{color:var(--gold);background:#332b21;border-color:#74583b}
input{accent-color:var(--gold);margin:0;min-width:80px}
button:focus-visible,input:focus-visible,summary:focus-visible{outline:2px solid #e8c07e;outline-offset:3px}
button:hover{background:#263032;color:white}
.studio{display:grid;grid-template-columns:minmax(0,1fr) clamp(340px,31%,450px);gap:clamp(20px,3vw,40px);padding-bottom:20px}
.chart{border-block:1px solid var(--line);padding-top:12px}
.chart svg{overflow:visible;width:100%;display:block;touch-action:pan-y}
#plot{height:clamp(310px,40vh,500px);cursor:crosshair}
#floor{width:100%;height:220px;display:block}
.plan{display:grid;grid-template-columns:repeat(2,minmax(0,1fr)) minmax(240px,1fr);gap:clamp(16px,2.2vw,42px);margin-top:12px}
.plan figure{margin:0}
.plan canvas{display:block;width:100%;aspect-ratio:1;cursor:crosshair;outline:1px solid var(--line);image-rendering:pixelated}
.plan figcaption{padding:10px 0;display:grid;gap:4px}
.plan figcaption>span{font-size:14px;color:var(--soft)}
.terrain-nav{display:flex;flex-direction:column;justify-content:center;align-items:flex-start;gap:15px}
.plan .value{font-size:21px;font-weight:600;line-height:1.26}
.plan .gradient{display:flex;width:100%;justify-content:space-between;font:13px var(--font);padding-top:12px;background:linear-gradient(to right,#202c2e 0%,#b88450 24%,#f8cb88 55%,#fff5dc 100%) top left/100% 7px no-repeat}
.terrain-nav input{width:100%}
.terrain-nav .read{font:15px/1.65 var(--font);color:var(--text);min-height:4.95em}
@media(max-width:850px){.plan{grid-template-columns:repeat(2,minmax(0,1fr))}.terrain-nav{grid-column:span 2;display:grid;grid-template-columns:1fr 1fr}.terrain-nav>*{max-width:100%}.plan .value{font-size:17px}}
@media(max-width:520px){.terrain-nav{display:flex;gap:8px}.plan{gap:10px}.plan .value{font-size:14px}.plan figcaption>span{font-size:13px}.plan .key{font-size:13px}}
.ctrl{border-top:1px solid var(--line);padding-block:14px}
.timebox input{flex:1}
.timebox{flex-wrap:nowrap}
output{font:18px var(--font);min-width:6.5ch;text-align:right}
.key b{font-weight:500;display:inline-flex;align-items:center;gap:7px}
.key i{display:inline-block;width:14px;height:4px;background:var(--c);border-radius:1px}
.small,.key{font-size:14px}
aside .row{padding-block:14px}
table{width:100%;border-collapse:collapse;font-variant-numeric:tabular-nums}
td,th{border-bottom:1px solid var(--line);padding:11px 0;text-align:right}
td:first-child,th:first-child{text-align:left}
td:not(:first-child){font-family:var(--font)}
td b{font-size:16px}
strong{font-variant-numeric:tabular-nums}
#headline{padding:18px 0 0;font-size:19px;line-height:1.4;color:var(--text)}
#note{margin-top:10px;font-size:15px}
.chip{display:inline-flex;align-items:center;gap:6px;color:var(--soft);font-size:14px}
.lower{border-top:1px solid var(--line);padding:24px 0 10px}
.lower .row{padding-bottom:8px}
.lower p{font-size:15px}
footer{padding-top:14px;border-top:1px solid var(--line)}
summary{cursor:pointer;color:var(--text)}
details{max-width:100%}
details p{margin-top:10px}
code{font:13px var(--font);overflow-wrap:anywhere;color:#b9d1c9}
@media(max-width:980px){.studio{grid-template-columns:1fr;gap:12px}#plot{height:310px}.ctrl{padding:10px 0;gap:8px}.title{padding:20px 0}h2{font-size:18px}.timebox{width:100%}.key{gap:9px}.title .meta{display:none}.lower{padding-top:18px}button{padding:7px 9px}.timebox button{min-width:6em}}
@media(max-width:540px){main{width:92%}.timebox,.ctrl nav{gap:8px}.timebox,.chip{font-size:14px}td,th{font-size:13px}th{letter-spacing:0}.key b{font-size:13px}.key i{width:10px}.ctrl nav button{font-size:13px}button{padding:7px}.meta{font-size:11px}header{gap:5px}.title p{font-size:15px}.title{gap:5px}.timebox output{font-size:15px}#headline{font-size:17px}}
</style></head>
<body><main>
<header><div class="key"><svg viewBox="0 0 36 36" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true"><path d="M3 13V4h10M23 4h10v9M3 23v9h10M23 32h10v-9M9 22l6-8 4 5 4-7 5 10z"/><path d="M10 26h16"/></svg>ПОЛИГОН <span style="color:#718282">/</span> 03</div><div class="meta">Проезд после подрыва · 20 тактов/с</div></header>
<section class="title row"><div><h1>Что осталось на дороге</h1><p>В каждом из трёх повторов танк получил приказ пройти 40 м к воротам через место, где стояла мишень.</p></div><div class="meta">Одна полоса · 16 секунд</div></section>
<div class="studio"><section class="chart">
<div class="row"><h2>Положение на дороге</h2><div class="key" id="legend"></div></div>
<svg id="plot" role="img" aria-label="Продвижение танков вдоль дороги с момента приказа"></svg>
<div class="ctrl">
<div class="timebox"><button id="go">▶ Старт</button><input id="seek" type="range" min="0" max="320" step="1" value="66" aria-label="Такты с момента приказа"><output id="now" for="seek"></output></div>
<nav id="jumps" aria-label="Ключевые моменты"></nav></div>
<p class="small">По вертикали показано продвижение центра танка вдоль полосы. Отклонение вбок учитывается отдельно. Линия мишени проходит в 33 м от старта.</p>
</section>
<aside>
<div class="row"><h2>Срез по времени</h2><span id="tick" class="meta"></span></div>
<table><thead><tr><th>Опыт</th><th>Вперёд, м</th><th>Вбок, м</th><th>До цели, м</th></tr></thead><tbody id="live"></tbody></table>
<p id="headline"></p><p id="note"></p>
</aside>
</div>
<section class="lower"><div class="row"><h2>Разрез дороги после удара</h2><label class="chip">Смещение от оси <select id="lanes" aria-label="Смещение от оси дороги"></select></label></div>
<svg id="floor" role="img" aria-label="Высота грунта в следе взрыва по семи продольным разрезам"></svg>
<p id="geology"></p></section>
<section class="lower" id="terrain"><div class="row"><h2>Грунт под мишенью</h2><nav aria-label="Время после подрыва"><button id="early">0,05 с</button><button id="late">2,25 с</button></nav></div>
<p>Оба квадрата показывают один участок 12,8 × 12,8 м сверху. Движение идёт снизу вверх. Чем светлее ячейка, тем сильнее опустилась поверхность. Голубой цвет обозначает поднятый грунт. Шаг сетки 10 см.</p>
<div class="plan">
<figure><canvas id="warm" width="512" height="512" role="img" aria-label="Глубина грунта, выбитого обычным зарядом"></canvas><figcaption id="warm-read"></figcaption></figure>
<figure><canvas id="cold" width="512" height="512" role="img" aria-label="Глубина воронки аннигиляции"></canvas><figcaption id="cold-read"></figcaption></figure>
<div class="terrain-nav">
<p class="value">Глубина в одной точке</p><div class="gradient" id="depth-key"></div>
<p class="read" id="read-depth"></p>
<p>Веди курсор по любой карте или выбери срез ползунком. Пунктир показывает тот же разрез, что и на профиле выше.</p>
<input type="range" min="0" max="127" value="64" id="cutx" aria-label="Ячейка по ширине дороги"><input type="range" min="0" max="127" value="64" id="cutz" aria-label="Ячейка по длине дороги">
</div>
</div></section>
<footer><details><summary>Как проверить опыт</summary>
<p>Три запуска <code>damage_fixture</code> с флагом <code>--drive</code>. На открытой дороге машина-мишень отсутствует. В двух других опытах заложен заряд внутри одной и той же цели. Через 45 тактов танку дают приказ двигаться. С этого момента отсчитывается время на графике. Контрольная линия соответствует позиции мишени до взрыва.</p>
<p>Профили взяты сразу перед приказом с шагом в полметра. Они описывают первую свободную ячейку над поверхностью. Подвижные обломки, корпус и запас места для поворота в высоту грунта не входят. Профиль не объясняет все решения планировщика. В начале эксперимента все 469 отсчётов совпали.</p>
<p>В каждом запуске проверены повторная загрузка, хэш перед приказом, итоговое состояние, а также равенство рядов наблюдений. Ниже указаны имя опыта, хэши на тактах 0, 45, 365 и SHA-256 исходного сохранения.</p><div id="proof"></div></details><div class="meta">Полигон v2 · Режим свободного управления</div></footer>
</main><script>
"use strict";
const raw=DATA_HERE;
const $=id=>document.getElementById(id);
const fmt=(x,n=2)=>Number(x).toFixed(n).replace(".",",").replace("-","−");
const colours=["#a3d8b8","#ffb371","#87c9fe"],names=["Свободно","Остов","Воронка"],dashes=["","7 4","2 4"];
const samples=[-55,-35,-16,0,16,35,55];
const line=(x,y,X,Y,colour="#384343",dash="")=>'<line x1="'+x+'" y1="'+y+'" x2="'+X+'" y2="'+Y+'" stroke="'+colour+'" stroke-dasharray="'+dash+'"/>';
function label(x,y,t,align="start",fill="#aab8b8"){
 return '<text x="'+x+'" y="'+y+'" fill="'+fill+'" font-family="Segoe UI,system-ui,sans-serif" font-size="12" text-anchor="'+align+'">'+t+'</text>';
}
function pen(i){return '<b><i style="--c:'+colours[i]+'"></i>'+names[i]+'</b>'}
function trace(pts,i){
 return '<polyline fill="none" stroke="'+colours[i]+'" stroke-width="2.4" points="'+pts.join(' ')+'" stroke-dasharray="'+dashes[i]+'" stroke-linejoin="round" stroke-linecap="round"/>';
}
const pos=(r,k)=>r.trace[k][2]-359,side=(r,k)=>r.trace[k][0]-540;
const goal=(r,k)=>Math.hypot(40-pos(r,k),side(r,k));
const crossing=raw.map(r=>r.trace.findIndex(p=>p[2]>=392));
const last=raw.map(r=>Math.max(...r.trace.map(p=>p[2]-359)));
const edges=[0,Math.max(1,crossing[0]),raw[0].trace.findIndex(p=>p[2]-359===last[0]),320];
let chart,paused=true,origin=0,frameId=0;
function sizes(svg){
 const w=svg.clientWidth,h=svg.clientHeight;
 svg.setAttribute('viewBox','0 0 '+w+' '+h);
 return {w,h,left:w>560?54:36,right:w-18,bottom:h-34,top:32};
}
function axes(){
 const a=sizes($('plot')), {left,right,top,bottom,w}=a;
 const x=k=>left+(right-left)*k/320,y=m=>bottom-(bottom-top)*m/40;
 chart={...a,x,y};
 let g='';
 for(let i=0;i<=320;i+=w<600?80:40){
  g+=line(x(i),top,x(i),bottom,'#273436')+label(x(i),bottom+21,fmt(i/20,0)+(i===320?" с":""),'middle');
 }
 for(let z of [0,10,20,30,40]){
  if(z===30&&w<560)continue;
  g+=line(left,y(z),right,y(z))+label(left-8,y(z)+4,z+(z===40?' м':''),'end');
 }
 g+=line(left,y(33),right,y(33),'#94a29d','4 6')+label(left+6,y(33)-7,'Мишень · 33 м');
 g+=label(left+6,top-11,'Приказ · 40 м');
 raw.forEach((r,i)=>g+=trace(r.trace.map((p,k)=>x(k).toFixed(2)+','+y(p[2]-359).toFixed(2)),i));
 $('plot').innerHTML=g+'<g id="cursor"></g>';
}
function show(index){
 let k=Math.min(320,Math.max(0,Math.round(index)));
 const {x,y,top,bottom}=chart;
 $('seek').value=k;$('now').textContent=fmt(k/20)+' с';$('tick').textContent='Такт '+(45+k);
 let g=line(x(k),top,x(k),bottom,'#ddd7c8'),rows="";
 raw.forEach((r,i)=>{
  g+='<circle cx="'+x(k)+'" cy="'+y(pos(r,k))+'" r="'+(7-i*1.6)+'" stroke="'+colours[i]+'" fill="'+(i===2?colours[i]:'#11191b')+'" stroke-width="1.8"/>';
  rows+='<tr><td class="keyCell"><span class="key">'+pen(i)+'</span></td><td>'+fmt(pos(r,k))+'</td><td>'+fmt(side(r,k))+'</td><td>'+fmt(goal(r,k))+'</td></tr>';
 });
 $('cursor').innerHTML=g;$('live').innerHTML=rows;
 let seen=crossing.filter(n=>n>=0&&n<=k).length;
 $('headline').textContent=k===0?'Приказ отдан через 2,25 с после начала опыта.':seen===0?'Во всех трёх опытах центр танка пока перед линией мишени.':seen===1&&crossing[0]>=0&&k>=crossing[0]?'Пока линию пересёк только танк на свободной дороге.':'Линию пересекли '+seen+' из трёх машин.';
 const ts=raw.map((r,i)=>Math.max(...r.trace.slice(0,k+1).map(p=>p[2]-359)));
 let note=[];
 if(k>=crossing[0]&&crossing[0]>=0)note.push('Первое пересечение в контроле через '+fmt(crossing[0]/20)+' с.');
 if(k>0)note.push('До линии мишени оставалось минимум '+fmt(Math.max(0,33-ts[1]))+' м при сохранившемся корпусе и '+fmt(Math.max(0,33-ts[2]))+' м при глубокой воронке.');
 if(k>=edges[2]&&edges[2]>0){
  const best=Math.min(...raw[0].trace.slice(0,k+1).map((_,j)=>goal(raw[0],j)));
  note.push('На свободной дороге минимальное расстояние до точки приказа составило '+fmt(best,3)+' м. Радиус прибытия '+fmt(raw[0].radius,2)+' м.');
 }
 if(k===320)note.push(raw[0].trace[k][6]?'К концу опыта приказ на свободной дороге всё ещё действовал.':'К концу опыта приказ на свободной дороге уже снят.');
 $('note').textContent=note.join(" ");
 for(let b of $('jumps').children)b.setAttribute('aria-pressed',String(Number(b.dataset.k)===k));
}
function section(){
 const a=sizes($('floor')),{left,right,top,bottom,w}=a;
 let slot=Number($('lanes').value);
 const values=raw.map(r=>r.after.map(row=>row[slot]/10));
 const lo=Math.floor(Math.min(...values.flat()))-0.2,hi=Math.ceil(Math.max(...values.flat()))+0.2;
 const x=k=>left+(right-left)*k/66,y=h=>top+(bottom-top)*(hi-h)/(hi-lo);
 let g="";
 for(let z=382;z<=414;z+=w<600?8:4){
  let k=(z-381)*2;
  g+=line(x(k),top,x(k),bottom,"#273436")+label(x(k),bottom+21,fmt(z-392,0)+(z===414?' м':''),'middle');
 }
 for(let h=Math.ceil(lo);h<=hi;h+=Math.max(1,Math.ceil((hi-lo)/4))){
  g+=line(left,y(h),right,y(h))+label(left-8,y(h)+3,fmt(h,0),'end');
 }
 for(let [k,s] of [[22,'Мишень'],[36,'Приказ']]){
  g+=line(x(k),top,x(k),bottom,'#94a29d','4 4')+label(x(k),top-7,s,'middle');
 }
 values.forEach((v,i)=>g+=trace(v.map((h,k)=>x(k).toFixed(2)+','+y(h).toFixed(2)),i));
 $('floor').innerHTML=g;
 const losses=values.map(v=>Math.max(...v.map((a,i)=>values[0][i]-a)));
 $('geology').textContent='Высота в метрах. Справа виден ангар. За ноль по горизонтали принята линия мишени. На этом разрезе самая глубокая потеря грунта после обычного взрыва — '+fmt(losses[1],1)+' м, после аннигиляции — '+fmt(losses[2],1)+' м.';
}
function stop(){cancelAnimationFrame(frameId);paused=true;$('go').textContent='▶ Старт'}
function choose(k){stop();show(k)}
function advance(t){
 if(paused)return;
 const k=Math.floor(Math.max(0,t-origin)*.02);
 show(k);
 if(k>=320){stop();return}
 frameId=requestAnimationFrame(advance)
}
$('legend').innerHTML=raw.map((_,i)=>pen(i)).join('');
$('proof').innerHTML=raw.map(r=>'<p><code>'+r.name+' · '+r.hashes.join(' → ')+'<br>'+r.snapshot+'</code></p>').join('');
$('lanes').replaceChildren(...samples.map((v,i)=>new Option((v>0?'+':'')+fmt(v/10,1)+' м',i,i===3,i===3)));
const maps=['warm','cold'],labels=['Обычный заряд','Аннигиляция'];
let epoch=1;
const clampTile=v=>Math.max(0,Math.min(127,Math.floor(v)));
const palette=[[0,32,44,46],[.24,184,132,80],[.55,248,203,136],[1,255,245,220]];
const span=Math.max(1,...raw.slice(1).map(r=>Math.max(...r.maps.map(g=>Math.max(...g)))));
function paintTone(n){
 if(n<0)return [109,167,196];
 const u=Math.max(n/span,0);
 const b=palette.findIndex((v,i)=>i>0&&u<=v[0]);
 const prev=palette[b-1],next=palette[b],f=(u-prev[0])/(next[0]-prev[0]);
 return [1,2,3].map(i=>Math.round(prev[i]*(1-f)+next[i]*f))
}
const cache=raw.slice(1).map(r=>r.maps.map(plane=>{
 const tile=document.createElement("canvas");tile.width=tile.height=128;
 const ctx=tile.getContext("2d"),im=ctx.createImageData(128,128);
 plane.forEach((v,k)=>{
  const x=k%128,z=Math.floor(k/128);
  im.data.set([...paintTone(v),255],4*((127-z)*128+x))
 });
 ctx.putImageData(im,0,0);
 return tile
}));
function pins(){
 const i=+$('cutx').value,j=+$('cutz').value,index=128*j+i;
 const dx=(i-64)/10,dz=(j-64)/10;
 $('read-depth').innerHTML='X '+fmt(dx,1)+' м · Z '+fmt(dz,1)+' м<br>'+labels.map((s,k)=>s+' '+fmt(raw[k+1].maps[epoch][index]/10,1)+' м').join('<br>');
 maps.forEach((id,k)=>{
  const canvas=$(id),ctx=canvas.getContext('2d');
  ctx.imageSmoothingEnabled=false;
  ctx.drawImage(cache[k][epoch],0,0,512,512);
  ctx.save();ctx.lineWidth=2;ctx.strokeStyle='#e7e4cbb0';ctx.setLineDash([6,10]);
  const slot=4*(samples[+$('lanes').value]+64)+2;
  ctx.beginPath();ctx.moveTo(slot,0);ctx.lineTo(slot,512);ctx.stroke();ctx.restore();
  const x=i*4+2,z=(127-j)*4+2;
  ctx.beginPath();ctx.arc(x,z,9,0,2*Math.PI);
  ctx.strokeStyle='#0b1316';ctx.lineWidth=6;ctx.stroke();ctx.strokeStyle='#fafbed';ctx.lineWidth=3;ctx.stroke()
 })
}
function plan(value){
 epoch=value;
 $('early').setAttribute('aria-pressed',String(!value));
 $('late').setAttribute('aria-pressed',String(!!value));
 maps.forEach((id,k)=>{
  const plane=raw[k+1].maps[epoch],area=plane.filter(v=>v>0).length*.01;
  $(id+'-read').innerHTML='<b>'+labels[k]+'</b><span>'+fmt(area,2)+' м² ниже исходного уровня<br>Глубина до '+fmt(Math.max(...plane)/10,1)+' м</span>'
 });
 pins()
}
maps.forEach(id=>{
 const canvas=$(id);
 const locate=e=>{
  const b=canvas.getBoundingClientRect();
  $('cutx').value=clampTile(128*(e.clientX-b.left)/b.width);
  $('cutz').value=127-clampTile(128*(e.clientY-b.top)/b.height);
  pins()
 };
 canvas.onpointerdown=locate;
 canvas.onpointermove=e=>{if(e.pointerType==='mouse')locate(e)}
});
$('depth-key').innerHTML=[0,.5,1].map(f=>'<span>'+fmt(f*span/10,f===0?0:2)+' м</span>').join('');
$('cutx').oninput=$('cutz').oninput=pins;
$('early').onclick=()=>plan(0);$('late').onclick=()=>plan(1);
plan(1);
$('lanes').onchange=()=>{section();pins()};
$('go').onclick=()=>{
 if(!paused){stop();return}
 if(+seek.value>=320)show(0);
 origin=performance.now()-(+seek.value)*50;paused=false;$('go').textContent='Ⅱ Пауза';frameId=requestAnimationFrame(advance)
};
$('seek').oninput=e=>choose(Number(e.target.value));
$('jumps').replaceChildren(...edges.filter(k=>k>=0).map(k=>{
 const b=document.createElement("button");b.type="button";b.dataset.k=k;b.textContent=k===0?'Приказ':k===320?'16 с':fmt(k/20)+' с';b.onclick=()=>choose(k);return b
}));
function point(e){const a=$('plot').getBoundingClientRect();choose(320*(e.clientX-a.left-chart.left)/(chart.right-chart.left))}
$('plot').onpointerdown=e=>{$("plot").setPointerCapture(e.pointerId);point(e)};
$('plot').onpointermove=e=>{if($("plot").hasPointerCapture(e.pointerId))point(e)};
document.addEventListener("visibilitychange",()=>{if(document.hidden)stop()});
function fit(){axes();show(+seek.value);section()}
const seek=$("seek");
seek.value=edges[1];
fit();
window.addEventListener("resize",fit);
</script></body></html>'''


def main():
    parser = argparse.ArgumentParser(description="Review three --drive trials of combat on the proving ground.")
    for key in ["open", "blast", "annihilation"]:
        parser.add_argument(key, type=Path)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    html = report([args.open, args.blast, args.annihilation])
    with args.out.open("x", encoding="utf-8") as file:
        file.write(html)


if __name__ == "__main__":
    main()

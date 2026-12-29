/* node --test scripts/studio_editor/relief.test.cjs
 * Optional local A/B timing with an existing HTML bundle:
 * node scripts/studio_editor/relief.test.cjs out/Voxel-Studio.html */
"use strict";
const assert=require("node:assert/strict");
const {test}=require("node:test");
const viewport=require("./viewport.js");

function canvas(width=96,height=96) {
  const noop=()=>{};
  const ctx={clearRect:noop,save:noop,restore:noop,transform:noop,
    putImageData:img=>{ctx.image=img.data;},
    drawImage:src=>{ctx.image=src.getContext("2d").image;},
    createImageData:(w,h)=>({data:new Uint8ClampedArray(w*h*4)})};
  return {width,height,getContext:()=>ctx};
}
global.document={createElement:()=>canvas()};

const to64=(pixel,side)=>Buffer.from(Array(side*side).fill(pixel).flat()).toString("base64");
const key="crag_cap_q0";
function sample({enabled=true,mirror=false,nx=128,ny=128,ao=255,rough=180,metal=0,
                 yaw=0,plan=false,physics=false,owner=key,albedo=110,tiles=1,gradient=false,
                 az=Math.atan2(.79,-.51),warm=false,bark=false}={}) {
  const p=(x,z)=>[x,1,z,0,1,0,(mirror?1-x:x)*tiles-2,z*tiles,
                  gradient && !x?0x656565:0xffffff];
  const geometry={[owner]:[p(0,0),p(0,1),p(1,0),p(1,0),p(0,1),p(1,1)]};
  const color=warm?[154,126,41]:[albedo,albedo,albedo];
  const stone={side:16,rgba:to64([...color,255],16)};
  const channels=[nx,ny,ao,rough,metal];
  if(enabled) stone.detail={finish:{[bark?owner:key]:[1,1]},
    maps:[to64(channels,16),to64([...channels,...(warm?color:[57,57,57])],8)]};
  const data={geometry,palette:{rock:"#999999",wood:"#BB9966"},surfaces:bark?{bark:stone}:{stone}};
  const layout={ground:()=>80,reserved:[],model:()=>({
    size:[16,6,16],boxes:[[0,0,0,16,6,16,bark?"wood":"rock",owner]]
  })};
  const api=viewport(layout,data), target=canvas();
  const scene=api.bake([{id:"crag",at:[0,0],yaw}],false,null,!physics);
  const view={focus:[8,6,8],az,zoom:20,
              el:plan?Math.PI/2:Math.atan2(1,Math.hypot(.79,.51))};
  const {owners}=api.render(target,scene,view,{grid:0});
  const pixels=target.getContext("2d").image;
  const center=48*96+48;
  assert.equal(owners[center],0);
  return {pixels,owners,shadow:scene.light.depth,red:pixels[4*center],
          rgb:pixels.slice(4*center,4*center+3)};
}

test("warm rock scan keeps the granite grade on both mips without neutralising wood",()=>{
  const source={warm:true,rough:225,ao:246};
  const flat=sample({...source,enabled:false}).rgb;
  for(const tiles of [1,20]) {
    const stone=sample({...source,tiles}).rgb;
    assert.ok(stone.every((v,i)=>Math.abs(v-flat[i])<=13));
    assert.ok(Math.max(...stone)-Math.min(...stone)<20);
    const wood=sample({...source,tiles,bark:true,owner:"shore_log_q0"}).rgb;
    assert.ok(wood[0]-wood[2]>65);
  }
});

test("mirrored UV, positive V and quarter turns follow the world sun",()=>{
  assert.ok(sample({nx:197,mirror:true}).red>sample({nx:197}).red+18);
  assert.ok(sample({ny:197}).red>sample({ny:59}).red+12);
  assert.ok(sample({nx:197,yaw:2}).red>sample({nx:197}).red+18);
});

test("ORM channels, welded tint and minification each affect the actual raster",()=>{
  const clear=sample().red;
  assert.ok(sample({ao:30}).red<clear-20);
  assert.ok(sample({rough:52}).red>sample({rough:251}).red+14);
  assert.ok(sample({rough:52}).red>sample({rough:52,az:0}).red+15);
  assert.notEqual(sample({metal:255}).red,clear);
  assert.ok(sample({tiles:20}).red<clear-35);
  const gradient=sample({gradient:true});
  const reds=new Set();
  for(let j=43;j<53;j++) for(let i=43;i<53;i++) reds.add(gradient.pixels[4*(j*96+i)]);
  assert.ok(reds.size>5,"smooth variation inside triangles");
});

test("geometry, shadow depth, selection IDs, plan and physical display are stable",()=>{
  const rich=sample(),flat=sample({enabled:false});
  assert.deepEqual(rich.owners,flat.owners);
  assert.deepEqual(rich.shadow,flat.shadow);
  assert.notDeepEqual(rich.pixels,flat.pixels);
  for(const state of [{plan:true},{physics:true},{owner:"fab_heap_q0"}]) {
    assert.deepEqual(sample(state).pixels,sample({...state,enabled:false}).pixels);
  }
});

if(process.argv[2]?.endsWith(".html")) test("local quay A/B at fixed camera angles",()=>{
  const fs=require("node:fs");
  const html=fs.readFileSync(process.argv[2],"utf8");
  const json=html.split('<script type="application/json" id="bundle">')[1].split("</script>")[0];
  const data=JSON.parse(json);
  global.studioBodyPreview=require("./body_preview.js");
  const layout=require("./layout.js");
  const recipes=require("./recipes.js")(data,layout);
  const {L,list,map}=recipes.manual(data.scenes.quay);
  const stripped={...data,surfaces:Object.fromEntries(Object.entries(data.surfaces)
    .map(([id,{side,rgba}])=>[id,{side,rgba}]))};
  function bench(bundle) {
    const api=viewport(L,bundle),target=canvas(900,640);
    const start=performance.now();
    const scene=api.bake(list,false,map,true);
    const elapsed=performance.now()-start;
    const view=api.fitView(scene.extent,target.width,target.height);
    const times=[];
    return {scene,elapsed,times,frame(i) {
      const before=performance.now();
      const result=api.render(target,scene,{...view,az:view.az+.04*i},{grid:0});
      if(i>=0) times.push(performance.now()-before);
      return result.owners;
    }};
  }
  const a=bench(stripped),b=bench(data);
  const frames=new Set(b.scene.objects.map(o=>o.texture?.frame).filter(Boolean));
  assert.ok(frames.size>0,"bundle must include --surfaces and a quay owner");
  for(let i=-3;i<9;i++) {
    const left=i%2?a:b,right=i%2?b:a;
    assert.deepEqual(left.frame(i),right.frame(i));
  }
  const median=t=>t.sort((x,y)=>x-y)[4];
  console.log({bakeMs:[a.elapsed,b.elapsed],medianFrameMs:[median(a.times),median(b.times)],
    frameBytes:[...frames].reduce((n,f)=>n+f.byteLength,0),
    detailChars:JSON.stringify(data.surfaces).length-JSON.stringify(stripped.surfaces).length});
});

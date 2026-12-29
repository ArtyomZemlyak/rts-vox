"use strict";
const test=require("node:test"), assert=require("node:assert/strict");
const {camera,lightFrame,windowTiles,sample,stamp,cut,pose,objects,meshData,
  decodePixel,editAt}=require("./view.js");
const {forestBatch,treeRuns,roadField,sun,shoreField,colors,extinction,
  refinement,chooseDetail,neighbours,heightsPage,tilesForPass,shoreDetail,sampleLimit}=require("./view.js");
const land=require("./land.js");

function reliefField(x,z) {
  const offsets=Buffer.alloc(49*49);
  offsets[7*49+6]=22;offsets[9*49+4]=251;
  const p={size:[384,640,384],cols:24,rows:24,cell:16,origin:[0,0],
    focus:[170,80,170,96],interpolated:true,
    relief:[{origin:[x,z],cell:1,size:[49,49],offsets:offsets.toString("hex")}]};
  const s={base:new Int32Array(24*24).fill(80),heights:new Float32Array(24*24).fill(80)};
  s.heightAt=land.sampler(s,p);
  return {p,s};
}
test("zoom recovers signed +22 and −5 nodes between unchanged field centres",()=>{
  const {p,s}=reliefField(145,145),cam=camera(p);
  const candidates=refinement(p,s);
  const {active,factor}=chooseDetail(p,cam.frame(800,600),candidates);
  assert.equal(factor,16);assert.equal(active.size,1);
  const tile=active.get(5);
  assert.equal(neighbours(p,tile.key,active),15);
  const side=8*factor+3;
  const data=heightsPage(p,s,tile,factor,15,new Float32Array(side*side));
  const y=(x,z)=>data[(z-120+1)*side+(x-120+1)];
  assert.equal(sample(p,s,151,152),80);
  assert.equal(y(151,152),102);
  assert.equal(y(149,154),75);
  assert.equal(y(120,151),80);
  const rows=tilesForPass(p,[0,0,1,1],active);
  assert.equal(rows.length,15*5);
  for(let i=0;i<rows.length;i+=5)assert.ok(rows[i]!==8||rows[i+1]!==8);
  assert.deepEqual(refinement({...p,interpolated:false},s),[]);
  assert.deepEqual(refinement({...p,relief:[]},s),[]);
});

test("odd cell steps and displaced patch origins never query fractional dm",()=>{
  const {p,s}=reliefField(145,145);
  const q={...p,cell:5,size:[120,600,120],focus:[64,80,64,35],
    relief:[{origin:[39,41],size:[7,7],cell:2}]};
  let visits=0;
  s.heightAt=(a,b)=>{assert.ok(Number.isInteger(a)&&Number.isInteger(b));visits++;return 80;};
  const c=refinement(q,s);
  assert.ok(c.every(t=>t.spacing===1));
  const selected=chooseDetail(q,camera(q).frame(700,580),c);
  assert.equal(selected.factor,5);
  for(const factor of [2,4,5]) heightsPage(q,s,c[0],factor,15,new Float32Array((8*factor+3)**2));
  assert.ok(visits>0);
});

test("adjacent detail pages use the same edge and one-node normal apron",()=>{
  const {p,s}=reliefField(242,145);
  const active=new Map(refinement(p,s).map(t=>[t.key,t]));
  const side=131;
  const field=id=>heightsPage(p,s,active.get(id),16,neighbours(p,id,active),new Float32Array(side*side));
  const a=field(5),b=field(6);
  assert.equal(neighbours(p,5,active)&2,0);assert.equal(neighbours(p,6,active)&1,0);
  for(let j=0;j<side;j++)for(let i=0;i<3;i++)assert.equal(a[j*side+128+i],b[j*side+i]);
  assert.equal(a[33*side+129],102);
  s.base.fill(89);s.heights.fill(89);
  assert.equal(field(6)[33*side+1],111);
});

test("patch window respects the node budget, uses base mesh in orbit and skips off-screen work",()=>{
  const p={size:[8192,4096,8192],cell:16,cols:512,rows:512,origin:[0,0]};
  const f={k:.21,matrix:new Float32Array(16)};
  const candidates=Array.from({length:750},(_,key)=>({x:key,y:0,z:0,spacing:1,half:100,key}));
  const b=chooseDetail(p,f,candidates);
  assert.ok(b.factor>1&&b.active.size*(8*b.factor+3)**2<=sampleLimit);
  assert.equal(chooseDetail(p,{...f,k:11},candidates).active.size,0);
  f.matrix[12]=2;
  assert.equal(chooseDetail(p,f,candidates).active.size,0);
});

test("shoreline detail stays visual and respects explicit grass removal",()=>{
  const {p,s}=reliefField(145,145);
  s.grass=new Uint8Array(24*24).fill(255);
  const levels=new Map(Array.from({length:60},(_,i)=>[i+55,80]));
  const shapes={grass:true,crag_chip_q0:true,crag_cap_q0:true};
  const a=shoreDetail(p,s,levels,shapes);
  assert.ok(a.length);
  assert.ok(a.every(o=>o.ambient&&o.index===-1&&o.key!=="grass"));
  assert.deepEqual(a,shoreDetail(p,s,levels,shapes));
  assert.equal(s.base[0],80);
  assert.deepEqual(shoreDetail(p,s,new Map(),shapes),[]);
});

test("shallow water attenuates warm sand on the sun and outgoing paths",()=>{
  assert.ok(extinction[0]>extinction[1]&&extinction[1]>extinction[2]);
  const pass=(dm,y)=>extinction.map(c=>Math.exp(-dm*c*(
    1/Math.sqrt(.44+.56*y*y)+.85/Math.sqrt(.44+.56*sun[1]**2))));
  const one=pass(1,1),two=pass(2,.78),deep=pass(9,.78);
  assert.ok(one[0]>.25&&one[2]>.48);
  assert.ok(two[0]<.17&&two[2]>two[0]*2.6);
  assert.ok(deep.every(x=>x<.02));
  assert.deepEqual(pass(0,1),[1,1,1]);
});

test("wet edge follows moved seed boxes and clamped bank heights without overwriting material",()=>{
  const p={cols:6,rows:5,cell:10,origin:[16,8]};
  const y=new Float32Array(30).fill(125), m=new Uint8Array(120);
  for(let i=0;i<30;i++){m[4*i+1]=255;m[4*i+2]=17;m[4*i+3]=52;}
  y[2+6*2]=132;
  const upper={x:41,z:33,dx:28,dz:21,y:125,dy:1};
  const lower={x:41,z:33,dx:17,dz:14,y:122,dy:3};
  shoreField(p,y,[upper,lower],m);
  assert.equal(m[(1+6*2)*4],255);
  assert.equal(m[(2+6*2)*4],0);
  assert.equal(m[(5+6*2)*4],0);
  assert.ok(m[(2+6*4)*4]>0&&m[(2+6*4)*4]<255);
  for(let k=0;k<30;k++)assert.deepEqual([...m.slice(k*4+1,k*4+4)],[255,17,52]);
  const second=new Uint8Array(120);shoreField(p,y,[lower,upper],second);
  for(let k=0;k<30;k++)assert.equal(second[k*4],m[k*4]);
});

test("native ground pins keep a distinct palette and the sun clears the viewing axis",()=>{
  assert.equal(new Set([0,6,7,8,10].map(id=>colors[id].join(","))).size,5);
  assert.ok(colors[6][2]>colors[6][0]&&colors[7][1]>colors[7][0]);
  assert.ok(colors[8][0]-colors[8][1]>32&&colors[10][1]>colors[8][1]+50);
  const back=camera({size:[4096,1024,4096]}).frame(800,600).back;
  const parallel=sun.reduce((s,v,i)=>s+v*back[i],0);
  assert.ok(parallel<.6&&sun[1]>.5);
});

test("native roots stored once, view walks patch ranges with near and overview LOD",()=>{
  const p={size:[10000,1024,10000],cell:16,rows:625,cols:625,focus:[140,80,140,200],
    trees:[[141,80,144,52],[445,79,144,52],[145,80,141,48],[9178,90,9151,52]]};
  const a=forestBatch(p);
  assert.equal(a.tiles.length,3);
  assert.deepEqual([...a.data.slice(0,7)],[141.5,80,144.5,65532,28,52,28]);
  assert.equal(forestBatch({...p,scatteredForest:false}).data[4],18);
  const c=camera(p);c.top();
  const f=c.frame(800,600);
  assert.deepEqual(treeRuns(a.tiles,f.matrix,f.k,0),[{start:0,count:2,level:3}]);
  const d=camera({...p,focus:[5000,80,5000,12000]});d.top();
  const all=d.frame(800,600);
  assert.deepEqual(treeRuns(a.tiles,all.matrix,all.k,0),[{start:0,count:4,level:0}]);
});

test("road mask uses true dm width and joins nearest segments without tiling seams",()=>{
  const p={size:[250,320,180],roads:[{width:21,points:[[20,50],[180,50],[180,95]]}]};
  const {w,h,pixels}=roadField(p);
  assert.deepEqual([w,h],[250,180]);
  assert.ok(pixels[50*w+120]>240);
  assert.ok(pixels[90*w+180]>240);
  assert.ok(pixels[59*w+120]>70&&pixels[59*w+120]<96);
  assert.equal(pixels[66*w+120],0);
  assert.equal(roadField({...p,roads:[]}).pixels.length,1);
});

const project={size:[10000,1024,10000],origin:[0,0],cell:16,cols:625,rows:625,
  focus:[5020,272,4150,1300]};
const close=(a,b,eps=.001)=>assert.ok(Math.abs(a-b)<eps,`${a} != ${b}`);
function projectPoint(m,p) {
  return [0,1,2].map(i=>m[i]*p[0]+m[4+i]*p[1]+m[8+i]*p[2]+m[12+i]);
}

test("camera in CSS pixels, inverted depth, centre, pan, zoom pin and top",()=>{
  const c=camera(project);
  for(const [dx,dy] of [[0,0],[97,25],[-35,-102]]) {
    c.orbit(dx,dy);
    const f=c.frame(1211,671);
    for(const [x,y,h] of [[29,7,.9],[807,255,.41],[1211,671,.5]]) {
      const a=projectPoint(f.matrix,f.point(x,y,h));
      close(a[0],2*x/f.width-1);close(a[1],1-2*y/f.height);close(a[2],2*h-1);
    }
    const start=f.plane(480,320);
    c.pan(25,-40,f);
    const shifted=c.frame(1211,671);
    shifted.plane(505,280).forEach((v,i)=>close(v,start[i]));
    c.zoom(-255,505,280,shifted,start);
    c.frame(1211,671).plane(505,280).forEach((v,i)=>close(v,start[i]));
  }
  c.home();c.top();
  const plan=c.frame(1000,500);
  assert.deepEqual(plan.plane(500,250),[5020,272,4150]);
  close(plan.plane(600,250)[0],5280);
  close(plan.plane(500,350)[2],4410);
  const f=camera({...project,focus:null,level:211}).frame(480,300);
  assert.deepEqual(f.center,[5000,211,5000]);close(f.span,4600);
});

test("shadow and visible tile bounds enclose every projected cell, including margins",()=>{
  const c=camera(project);
  for(const orbit of [[0,0],[380,-120],[220,200]]) {
    c.orbit(...orbit);
    const f=c.frame(840,544);
    const l=lightFrame(f,2048,143,631);
    for(const matrix of [f.matrix,l.matrix]) {
      const [x,z,w,d]=windowTiles(project,matrix,143,631);
      assert.ok(w*d>0&&w*d<=14*14);
      for(const h of [143,272,631])for(let i=0;i<625;i+=7)for(let j=0;j<625;j+=9){
        const [u,v]=projectPoint(matrix,[16*i+8,h,16*j+8]);
        if(Math.max(Math.abs(u),Math.abs(v))<=1)
          assert.ok(i+1>=x&&j+1>=z&&i+1<=x+w*48&&j+1<=z+d*48);
      }
    }
  }
  for(let i=0;i<2;i++)c.zoom(2000,420,272,c.frame(840,544));
  assert.deepEqual(windowTiles(project,c.frame(840,544).matrix,143,631),[0,0,14,14]);
});

test("field interpolation uses half-cell centres, shifted origin and clamped edges",()=>{
  const p={cell:5,cols:2,rows:2,origin:[12,9]},s={heights:new Float32Array([1,6,11,16])};
  assert.equal(sample(p,s,14,11),1);assert.equal(sample(p,s,19,16),16);
  close(sample(p,s,15,13),6);close(sample(p,s,0,50),11);
});

test("quarter turns rotate both physical bounds and the existing mesh orientation once",()=>{
  const m={size:[19,11,8],items:[[0,-3,0,19,8,8,2,"arc_c_wall_q3"]]};
  for(let yaw=0;yaw<4;yaw++)for(const scale of [1,2,3]){
    const [r]=stamp(m,{x:412,z:108,yaw,scale},81);
    assert.equal(Math.floor((r[0]+r[3])/2),412);
    assert.equal(Math.floor((r[2]+r[5])/2),108);
    assert.equal(r[1],81-3*scale);
    const [o]=objects([r],{arc_c_wall_q0:true});
    assert.equal(o.key,"arc_c_wall_q0");assert.equal(o.yaw,(yaw+3)%4);
    assert.equal(o.dx,(yaw%2?8:19)*scale);
  }
});

test("air operations leave an open hangar portal and recover the pitched ridge",()=>{
  const b=[0,0,0,168,72,148,3,"hangar",65];
  const air=[6,0,6,162,72,142,0,null,65],door=[42,0,0,126,46,6,0,null,65];
  const rows=[b,air,door,[-5,72,-6,173,78,154,3,"zinc",65],
     [19,78,-6,149,84,154,3,"zinc",65],[43,84,-6,125,90,154,3,"zinc",65]];
  const volume=a=>(a[3]-a[0])*(a[4]-a[1])*(a[5]-a[2]);
  const slabs=cut(b,air).flatMap(v=>cut(v,door));
  assert.equal(slabs.reduce((s,v)=>s+volume(v),0),volume(b)-volume(air)-volume(door));
  assert.ok(slabs.every(a=>!(a[0]<84&&a[3]>84&&a[2]<2&&a[5]>2&&a[1]<12)));
  assert.ok(slabs.some(a=>pose(a,b)[1]===2));
  const group=objects(rows,{gable_zinc:true});
  const g=group.at(-1);
  assert.deepEqual([g.key,g.y,g.dy,g.index],["gable_zinc",72,18,65]);
  assert.equal(group.length,slabs.length+1);
});

test("crown tiers form one rooted visual with a separate trunk and one edit id",()=>{
  const rows=[[10,80,10,14,100,14,5,"pine",37],[0,100,0,24,110,24,4,"pine",37],
    [3,110,3,21,120,21,4,"pine",37],[6,120,6,18,133,18,4,"pine",37]];
  const group=objects(rows,{});
  assert.deepEqual(group.map(o=>o.key),["pine_trunk","pine"]);
  for(const o of group)assert.deepEqual([o.x,o.y,o.z,o.dy,o.index,o.center],[12,80,12,53,37,true]);
});

test("MRT stores edit 511, no edit and background separately. A stroke uses segment distance",()=>{
  const f=camera(project).frame(800,600);
  const q=decodePixel(f,[0,0,128,2],400,300);
  assert.equal(q.index,511);
  close(q.x,f.center[0],.3);close(q.y,f.center[1],.3);
  assert.equal(decodePixel(f,[0,0,128,0],400,300).index,-1);
  assert.equal(decodePixel(f,[255,0,255,0],0,0),null);
  const cmds=[{kind:"raise",points:[[40,50],[120,50]],radius:7},
      {kind:"pond",points:[[70,51]],radius:4},{kind:"forest",points:[[70,51]],radius:90}];
  assert.equal(editAt(cmds,70,54),1);assert.equal(editAt(cmds,100,56),0);
  assert.equal(editAt(cmds,5,4),-1);
});

test("compact WKM3 stream is bit-identical to the nine-field import",()=>{
  const rows=[[0,0,0,0,1,0,0,0,0xfda157],[0,0,1,0,1,0,0,1,0xde7ad1],[1,0,0,0,1,0,1,0,0xabc120]];
  const bytes=meshData(rows);
  assert.equal(bytes.length,108);
  assert.equal(new DataView(bytes.buffer).getUint32(32,true),0xfda157);
  assert.deepEqual(meshData(Buffer.from(bytes).toString("base64")),bytes);
  assert.throws(()=>meshData("AAAA"),/triangle/);
});

// Shared channels for verified basin and combat recordings. Keep old captures
// readable, but reject partially copied new recordings and stale slot links.
'use strict';
// One sign for addition/removal, two 15-bit slots (range_colony::MAX_NODES).
const LINK_BITS=15, MAX_NODES=1<<LINK_BITS;
const fs=require('node:fs');
const path=require('node:path');
const assert=require('node:assert/strict');

module.exports=function graph(dir,frames,csv){
  const names=['strands','crosslinks','sensed','canopy'];
  const files=names.map(n=>fs.existsSync(path.join(dir,n+'.csv')));
  if(!files.some(Boolean))return null;
  assert.ok(files.every(Boolean),'incomplete graph channels');
  const first=(t)=>{assert.ok(frames[t],'invalid graph time');return frames[t]};
  frames[0].linkBits=LINK_BITS;
  for(const f of frames){f.bits=[];f.links=[];f.sense=[]}
  csv(dir,names[0],'tick,id,mask,band',([t,id,mask,band])=>{
    assert.ok(id>=0 && id<MAX_NODES && mask>=0 && mask<=15 && band>=0 && band<=16);
    first(t).bits.push(id*512+band*16+mask);
  });
  csv(dir,names[1],'tick,a,b,present',([t,a,b,live])=>{
    assert.ok(a>=0 && a<b && b<MAX_NODES && (live===0 || live===1));
    first(t).links.push((MAX_NODES*a+b)*(live?1:-1));
  });
  csv(dir,names[2],'tick,x,y,z,material,present',([t,x,y,z,m,live])=>{
    assert.ok(x>=0 && y>=0 && z>=0 && m>=17 && m<=19 && (live===0 || live===1));
    first(t).sense.push(x,y,z,live?m:-m);
  });
  csv(dir,names[3],'tick,scouts,bridges,flow,reinforced,fronts',([t,...a])=>{
    assert.ok(!first(t).canopy);
    first(t).canopy=a;
  });
  const state=[],edges=new Set(),faces=new Set();
  return function validate(f,positions,network=null,roles=null){
    const row=f.tick || f.a, tick=row[0];
    for(const bits of f.bits){
      const id=bits>>9;
      assert.ok(id<row[1]);
      state[id]=bits&511;
    }
    for(const change of f.links){
      if(change<0)assert.ok(edges.delete(-change),'missing link at '+tick);
      else{assert.ok(!edges.has(change));edges.add(change)}
    }
    for(let i=0;i<f.sense.length;i+=4){
      const m=f.sense[i+3],key=f.sense.slice(i,i+3).join('/')+'/'+Math.abs(m);
      if(m<0)assert.ok(faces.delete(key),'missing face at '+tick);
      else{assert.ok(!faces.has(key));faces.add(key)}
    }
    assert.equal(faces.size,row[4],'known faces at '+tick);
    let scouts=0,bridges=0,flow=0,fed=0,fronts=0;
    for(let i=0;i<row[1];i++){
      const bits=state[i],status=network?network[i][0]+2*network[i][1]:positions[i][4];
      if(bits===undefined || (!status && bits) || ((bits&7) && status!==3) ||
          ((bits&8) && ((bits&4) || bits>=16)) || ((bits&4) && i===0) ||
          (roles && (bits&7)!==roles[i]))throw Error('invalid strand at '+tick+' / '+i);
      scouts+=(bits>>3)&1;flow+=(bits>>2)&1;fronts+=bits&1;fed+=Number(bits>=32);
    }
    for(const code of edges){
      const i=code>>>LINK_BITS,j=code&(MAX_NODES-1),a=positions[i],b=positions[j];
      if(j>=row[1] || !a || !b)throw Error('missing crossing endpoint');
      const ai=network?network[i][0]+2*network[i][1]:a[4],bj=network?network[j][0]+2*network[j][1]:b[4];
      if(!(ai&1) || ai!==bj || (network?network[i][2]:a[3])===j || (network?network[j][2]:b[3])===i ||
          Math.max(Math.abs(a[0]-b[0]),Math.abs(a[2]-b[2]))!==1 || Math.abs(a[1]-b[1])>1)
        throw Error('invalid crossing at '+tick+' / '+i+' / '+j);
      if(ai===3)bridges++;
    }
    assert.deepEqual(f.canopy,[scouts,bridges,flow,fed,fronts],'graph census at '+tick);
  };
};

// Embedded in both offline players. Captures packaged before the format tag
// used 14 bits per endpoint. Never infer width from the largest active slot.
module.exports.linkWidth=function linkWidth(frames){
  const bits=frames[0].linkBits===undefined?14:frames[0].linkBits;
  const last=frames[frames.length-1];
  if((bits!==14 && bits!==15) || (frames[0].canopy && (last.a||last.tick)[1]>(1<<bits)))
    throw Error("Несовместимая разрядность связей");
  return bits;
};

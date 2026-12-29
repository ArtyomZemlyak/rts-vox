const test=require("node:test");
const assert=require("node:assert/strict");
const {objects,stamp,treeKey}=require("./view.js");
const {treeGrowth}=require("./sites.js");

const groups=[
  ["range_veteran",12,18,54],
  ["range_fir",14,9,60],
  ["pine_edge",8,8,32],
];
function source(radius,bare,h) {
  const items=[[radius-2,0,radius-2,radius+2,bare,radius+2,5,"pine"]];
  for(let i=0;i<3;i++) {
    const r=radius-Math.floor(radius/4)*i;
    items.push([radius-r,bare+(h-bare)*i/3,radius-r,radius+r,bare+(h-bare)*(i+1)/3,radius+r,4,"pine"]);
  }
  return {items,size:[radius*2,h,radius*2]};
}
const templates=groups.map(([name,...dims])=>{
  const {items}=source(...dims);
  return [name,items.map(row=>row.slice(0,7).map((x,j)=>j===6?x:x-items[0][j%3]))];
});

test("profile on a ghost, placement and imported tree remains the same at all LODs",()=>{
  for(const [name,...dims] of groups)for(let yaw=0;yaw<4;yaw++)for(let scale=1;scale<=3;scale++) {
    const rows=stamp(source(...dims),{x:171,z:419,scale,yaw},87);
    for(const index of [-1,2]) {
      for(const r of rows)r[8]=index;
      const [wood,leaf]=objects(rows,{},templates);
      assert.equal(wood.species,name);
      assert.equal(leaf.species,name);
      for(const part of [wood,leaf])assert.deepEqual([part.x,part.y,part.z,part.index],[171,87,419,index]);
      assert.equal(treeKey(wood,110,{}),name+"_limbs");
      assert.equal(treeKey(leaf,110,{}),name);
      assert.equal(treeKey(wood,52,{}),"pine_trunk");
      assert.equal(treeKey(leaf,52,{}),name+"_mid");
      assert.equal(treeKey(wood,15,{}),"pine_trunk");
      assert.equal(treeKey(leaf,15,{}),name+"_far");
    }
  }
});

test("forest brush accepts the exact growth of this site for every joint",()=>{
  for(const [name,...dims] of groups)for(let i=1;i<128;i++) {
    const x=i*28,z=120,k=treeGrowth(x,z);
    const rows=stamp(source(...dims),{x,z,scale:1,yaw:i%4},0);
    for(const b of rows)for(const j of [1,4])b[j]=27+Math.floor((b[j]*k+50)/100);
    assert.equal(objects(rows,{},templates)[1].species,name);
    rows[1][4]++;
    assert.ok(objects(rows,{},templates).every(o=>!o.species));
  }
});

test("unknown templates, partial tiers, extra crown and shifted edges retain the generic pine",()=>{
  const rows=source(14,9,60).items;
  const shifted=rows.map(row=>row.slice());
  shifted[2][3]--;
  for(const group of [shifted,rows.slice(0,3),rows.concat([rows[3]])]) {
    const [,leaf]=objects(group,{},templates);
    assert.equal(leaf.species,undefined);
    assert.equal(treeKey(leaf,120,{pine_close:true}),"pine_close");
  }
  const [,old]=objects(rows,{});
  assert.equal(treeKey(old,12,{pine_far:true}),"pine_far");
});

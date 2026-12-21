// terrain_common and gas_sampling are prepended by the host.
@group(0) @binding(8) var<storage,read_write> display:array<DisplayCell>;
@compute @workgroup_size(64)
fn build(@builtin(global_invocation_id) id:vec3<u32>) {
    let side=display_side();let i=id.x;
    if i>=side*side*side {return;}
    let cell=vec3<i32>(i32(i%side),i32(i/side%side),i32(i/(side*side)));
    var sample=display_cell(cell);
    // A centre sample alone cannot reject a wisp between display centres.
    // Bound the *whole* nearest-cell footprint by the maximum of the gas
    // corners supporting it. Ambiguous cells retain the original point test.
    if sample.detail.w<=0.001 && sample.matter.w<=0.12 {
        let ratio=p.charge.z/p.origin.w;
        let lo=max(vec3(0),vec3<i32>(floor(vec3<f32>(cell)*ratio-vec3(0.5))));
        let last=i32(round(f32(N)/ratio))-1;
        let edge=vec3<i32>(floor(vec3<f32>(cell+vec3(1))*ratio-vec3(0.5)))+vec3(1);
        let hi=select(min(vec3(N-1),edge),vec3(N-1),cell>=vec3(last));
        var peak=sample.matter.w;
        for(var z=lo.z;z<=hi.z;z++) {
            for(var y=lo.y;y<=hi.y;y++) {
                for(var x=lo.x;x<=hi.x;x++) {
                    peak=max(peak,visibility_potential(gas[u32(x+N*(y+N*z))].matter));
                }
            }
        }
        sample.matter.w=peak;
    }
    display[i]=sample;
}

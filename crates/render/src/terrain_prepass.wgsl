@group(0) @binding(2) var mesh_depth: texture_depth_2d;
struct Out { @location(1) surface_id:u32, @location(0) normal: vec4<f32>, @builtin(frag_depth) depth: f32 };
fn intersect_world(input:In) -> Out {
    let ndc=vec2(input.uv.x*2.0-1.0,1.0-input.uv.y*2.0);
    let near=p.world_from_clip*vec4(ndc,1.0,1.0);
    let far=p.world_from_clip*vec4(ndc,0.00001,1.0);
    let base=near.xyz/near.w;let rd=safe_direction(far.xyz/far.w-base);
    // Give the optional diagnostic section mesh a small depth interval in
    // front of the terrain ray. Normal rendering keeps this offset at zero.
    var ro=base+rd*p.look.z;
    var limit=length(far.xyz/far.w-ro);
    // Mesh-Depth Early-Z Ray Cap: stop raymarching terrain behind already-rendered
    // PBR buildings, tanks, walkers, and trees while letting coplanar intersections pass.
    let px=clamp(vec2<i32>(input.position.xy),vec2(0),vec2<i32>(textureDimensions(mesh_depth))-vec2(1));
    let md=textureLoad(mesh_depth,px,0);
    if md>0.0 {
        let mesh_w=p.world_from_clip*vec4(ndc,md,1.0);
        let mesh_t=dot(mesh_w.xyz/mesh_w.w-ro,rd);
        if mesh_t<=0.0 {discard;}
        limit=min(limit,mesh_t+0.02);
    }
    var cut_entry=false;
    if dot(p.section.xyz,p.section.xyz)>0.5 {
        let side=dot(ro,p.section.xyz)+p.section.w;
        let slope=dot(rd,p.section.xyz);
        if abs(slope)<0.000001 {
            if side<0.0 {discard;}
        } else {
            let crossing=-side/slope;
            if slope>0.0 && side<0.0 {
                if crossing>=limit {discard;}
                let advance=max(0.0,crossing)+0.001;
                ro+=rd*advance; limit-=advance; cut_entry=true;
            } else if slope<0.0 {
                limit=min(limit,crossing);
                if limit<=0.0 {discard;}
            }
        }
    }
    var hit=trace_terrain(ro,rd,limit,false);
    if hit.material==0u {discard;}
    if cut_entry && hit.t<0.01 {hit.normal=-p.section.xyz;}
    let clip=p.clip_from_world*vec4(ro+rd*hit.t,1.0);
    return Out(hit.material,vec4(hit.normal*0.5+vec3(0.5),1.0),clip.z/clip.w);
}

@fragment fn fragment(input:In) -> Out {
    return intersect_world(input);
}

struct MotionOut {
    @location(0) normal:vec4<f32>,
    @location(1) surface_id:u32,
    @location(2) velocity:vec2<f32>,
    @builtin(frag_depth) depth:f32,
}

// Only write where the physical hit wins the same reverse-Z test as colour.
// The raster velocity of a tree, chassis or turret in front remains intact.
@fragment fn motion_fragment(input:In) -> MotionOut {
    let hit = intersect_world(input);
    let clip = vec4(input.uv*vec2(2.0,-2.0)+vec2(-1.0,1.0),hit.depth,1.0);
    let now = p.stable_from_clip*clip;
    let prev = p.previous_from_clip*clip;
    var velocity = vec2(2.0); // off-screen history for points behind the old eye
    if prev.w>1e-6 && now.w>1e-6 {
        velocity = (now.xy/now.w-prev.xy/prev.w)*vec2(0.5,-0.5);
    }
    return MotionOut(hit.normal,hit.surface_id,velocity,hit.depth);
}

// The second depth target uses the very same water batch as section mode.
@group(0) @binding(22) var<storage,read> water_corners:array<vec4<f32>>;
@vertex fn water_vertex(@builtin(vertex_index) vertex:u32,@builtin(instance_index) instance:u32)->@builtin(position) vec4<f32> {
    let order=array<u32,6>(0u,1u,2u,0u,2u,3u);
    let q=water_corners[instance*4u+order[vertex]];
    var at=q.xyz;
    if q.w>0.5 && p.world_quality.x>0.5 {
        // A bank can retreat past the last wet cell during reconstruction.
        // Overlap its first earthen cell only. Opaque depth then cuts the
        // shoreline at the reconstructed slope, including in perspective.
        let opposite=water_corners[instance*4u+((order[vertex]+2u)&3u)];
        let corner=vec2<i32>(round(q.xz-opposite.xz));
        let cell=vec3<i32>(floor(vec3(0.5*(q.x+opposite.x),q.y-0.01,0.5*(q.z+opposite.z))));
        let ex=earth(packed_material(cell+vec3(corner.x,0,0)).y);
        let ez=earth(packed_material(cell+vec3(0,0,corner.y)).y);
        if ex {at.x+=0.94*f32(corner.x);}
        if ez {at.z+=0.94*f32(corner.y);}
        if !ex && !ez && earth(packed_material(cell+vec3(corner.x,0,corner.y)).y) {
            at.x+=0.94*f32(corner.x);
            at.z+=0.94*f32(corner.y);
        }
    }
    return p.clip_from_world*vec4(at,1.0);
}

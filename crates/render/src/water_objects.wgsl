// Optional secondary ray. The existing screen trace still owns the
// resolved part of the reflection. The hardware structure only contains
// opaque, drawable meshes. The live voxel field has final say on cover.
@group(1) @binding(0) var reflected_objects: acceleration_structure;
@group(1) @binding(1) var<storage, read> reflected_faces: array<vec2<u32>>;

const WATER_RAY_REACH:f32 = 600.;

struct ReflectedTriangle {
    t:f32,
    normal:vec3<f32>,
    albedo:vec3<f32>,
}

fn trace_opaque(origin:vec3<f32>, ray:vec3<f32>)->ReflectedTriangle {
    let miss = ReflectedTriangle(0.,vec3(0.),vec3(0.));
    // All lengths are decimetres. Reject non-finite/out-of-domain rays
    // before forming a hardware query (including a degenerate camera).
    let reach = WATER_RAY_REACH;
    let square = dot(ray,ray);
    if !(all(abs(origin)<vec3(1e6)) && square>.998 && square<1.002 && ray.y>0.) {
        return miss;
    }
    var query: ray_query;
    // Force opaque triangles. There are no AABBs or any-hit candidates.
    rayQueryInitialize(&query, reflected_objects, RayDesc(1u,255u,1.5,reach,origin,ray));
    if rayQueryProceed(&query) {return miss;}
    let hit = rayQueryGetCommittedIntersection(&query);
    if hit.kind != 1u {return miss;}
    let t = hit.t;
    let tag = hit.instance_custom_data;
    let count = arrayLength(&reflected_faces);
    if !(t>=1.5 && t<reach) || tag>=count {return miss;}
    let instance = reflected_faces[tag];
    let face = instance.x + hit.primitive_index;
    if face>=count {return miss;}

    let record = reflected_faces[face];
    let local_n = unpack4x8snorm(record.x).xyz;
    let n0 = safe_direction((local_n*hit.world_to_object).xyz);
    let n = select(n0,-n0,dot(n0,ray)>0.);
    let root = unpack4x8unorm(record.y).rgb * unpack4x8unorm(instance.y).rgb;

    return ReflectedTriangle(t,n,root*root);
}

fn reflect_opaque(origin:vec3<f32>, ray:vec3<f32>, sun:vec3<f32>,
                  rough:f32, backdrop:vec3<f32>)->vec3<f32> {
    let hit = trace_opaque(origin,ray);
    let t = hit.t;
    let reach = WATER_RAY_REACH;
    if t<=0. {return backdrop;}
    // A bank can stand between the water and an otherwise visible mesh.
    // Exclude the coarser occupancy shadow of the reflected object itself.
    let bias = .24;
    if trace_terrain(origin+ray*bias,ray,t-2.*bias,false).material!=0u {return backdrop;}
    let pos = origin + ray*t;
    let albedo = hit.albedo;
    let n = hit.normal;
    let key = max(dot(n,sun),0.);
    var direct = vec3(0.);
    if key>0. && sun.y>0. && p.sun.w>0. {
        let visibility = mesh_sun_visibility(pos+n*.28,n);
        direct = surface_sun(scene_sky,pos,sun) * (key*cloud_light(pos)*visibility);
    }
    let sky = surface_irradiance(scene_sky,n,eval_sky_sh(n));
    let lit = albedo*(sky+direct);
    // Only the reflected leg. The ordinary pass adds the path to the eye,
    // wave response, glints and dielectric Fresnel once for the full scene.
    let rgb = physical_aerial_haze(lit,pos,origin,sun,p.sun.w,p.sky,1.,false);
    let confidence = (1.-smoothstep(reach*.74,reach,t))*(1.-smoothstep(.28,.65,rough));
    return mix(backdrop,clamp(rgb,vec3(0.),vec3(8.)),confidence);
}

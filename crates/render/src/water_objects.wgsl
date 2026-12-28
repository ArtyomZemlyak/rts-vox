// Optional secondary ray. The screen trace owns resolved reflections.
// The shared scene handles opaque meshes and cutout crowns. The live
// voxel field has final say on cover.
const WATER_RAY_REACH:f32 = 600.;

struct ReflectedTriangle {
    t:f32,
    normal:vec3<f32>,
    material:PtSurface,
}

fn trace_opaque(origin:vec3<f32>, ray:vec3<f32>)->ReflectedTriangle {
    let miss = ReflectedTriangle(0.,vec3(0.),PtSurface(vec3(0.),1.,0.,vec3(0.)));
    // All lengths are decimetres. Reject non-finite/out-of-domain rays
    // before forming a hardware query (including a degenerate camera).
    let reach = WATER_RAY_REACH;
    let square = dot(ray,ray);
    if !(all(abs(origin)<vec3(1e6)) && square>.998 && square<1.002 && ray.y>0.) {
        return miss;
    }
    let hit = ray_surface(origin, ray, 1.5, reach, false);
    if !(hit.t > 0. && hit.t < reach) { return miss; }
    return ReflectedTriangle(hit.t,hit.normal,pt_mesh_surface(hit.tint,hit.face));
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
    var mat = hit.material;
    // Reflected roughness also sees the distribution of water normals.
    // Avoid unresolved sun pinpoints on a highly polished edge.
    mat.roughness = clamp(sqrt(mat.roughness*mat.roughness+.68*rough*rough),.16,1.);
    let n = hit.normal;
    let key = max(dot(n,sun),0.);
    var direct = vec3(0.);
    if key>0. && sun.y>0. && p.sun.w>0. {
        // A reflection can be outside the camera's cascades.
        let source = pos+n*.28;
        let visibility = min(mesh_sun_visibility(source,n),ridge_sun(source,sun,240.));
        direct = surface_sun(scene_sky,pos,sun) * (cloud_light(pos)*visibility)
            * pt_response(mat,n,-ray,sun);
    }
    let sky = surface_irradiance(scene_sky,n,eval_sky_sh(n));
    let lobe = reflect(ray,n);
    let env = reflected_probe(scene_sky,n,lobe,mat.roughness);
    let nv = dot(-ray,n);
    var highlight = env.rgb*probe_fresnel(pt_f0(mat),nv,mat.roughness);
    if env.w<=0. {
        let ambient = surface_irradiance(scene_sky,lobe,eval_sky_sh(lobe));
        highlight = mix(ambient,sky,mat.roughness*mat.roughness)*pt_fresnel(pt_f0(mat),nv);
    }
    var lit = pt_diffuse(mat)*sky+highlight+direct+mat.emission;
    if p.energy_count.x > 0. {
        let mask = reflected_flash_mask(pos,n);
        if mask != 0u {lit += battle_energy_light(mask,pos,n,lit,-ray,.15);}
    }
    // Only the reflected leg. The ordinary pass adds the path to the eye,
    // wave response, glints and dielectric Fresnel once for the full scene.
    let rgb = physical_aerial_haze(lit,pos,origin,sun,p.sun.w,p.sky,1.,false);
    let confidence = (1.-smoothstep(reach*.74,reach,t))*(1.-smoothstep(.28,.65,rough));
    return mix(backdrop,clamp(rgb,vec3(0.),vec3(8.)),confidence);
}

// A reflected point can be outside the camera, so the water pixel's
// light list would be unrelated. Rank the local flash sources by their
// attenuated energy. At most two existing voxel shadow tests per hit.
fn reflected_flash_mask(pos:vec3<f32>, n:vec3<f32>)->u32 {
    var first = 0u;
    var second = 0u;
    var a = .0;
    var b = .0;
    let count = min(u32(p.energy_count.x),24u);
    for (var i = 0u; i < count; i++) {
        let e = p.energy_sources[i];
        if (e.energy.w <= 0. && e.beam.w <= 0.) || e.weapon.x > 4.5 {continue;}
        let delta = select(e.beam.xyz,e.energy.xyz,e.energy.w > 0.) - pos;
        let d2 = dot(delta,delta);
        if dot(n,delta) <= 0. || (e.weapon.x > 3.5 && d2 >= 900.) {continue;}
        let energy = select(select(e.beam.w*e.beam.w,1.,e.energy.w>0.),e.energy.w,e.weapon.x>2.5);
        let score = energy / (60. + d2);
        if score > a {
            second = first;
            b = a;
            a = score;
            first = 1u << i;
        } else if score > b {
            b = score;
            second = 1u << i;
        }
    }
    return first | second;
}

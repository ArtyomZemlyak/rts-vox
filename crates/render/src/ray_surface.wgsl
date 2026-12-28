// A shared traversal for water, sun visibility and radiance paths.
// The top bit of a face base is set only for a cutout BLAS. Its records
// are (normal+material, albedo+emission) followed by 64 opacity bits.
// Fully opaque objects still use the original single row and hardware
// confirmation. There are no procedural AABBs in this scene.
@group(1) @binding(0) var ray_objects: acceleration_structure;
@group(1) @binding(1) var<storage, read> ray_faces: array<vec2<u32>>;
const RAY_CUTOUT: u32 = 0x80000000u;
const RAY_BAD_FACE: u32 = 0xffffffffu;
const RAY_LEAF_LIMIT: u32 = 24u;

struct RaySurface {
    t: f32,              // -1: use the raster fallback, 0: sky
    normal: vec3<f32>,
    face: vec2<u32>,
    tint: u32,
}

fn ray_empty(t: f32) -> RaySurface {
    return RaySurface(t, vec3(0.), vec2(0u), 0u);
}

// Test the ID before multiplying by the stride. A truncated pair or an
// invalid primitive must never wrap into another material or mask.
fn ray_row(tag: u32, primitive: u32) -> u32 {
    let count = arrayLength(&ray_faces);
    if tag >= count { return RAY_BAD_FACE; }
    let head = ray_faces[tag].x;
    let base = head & ~RAY_CUTOUT;
    let step = 1u + (head >> 31u);
    if base >= count || primitive >= (count - base) / step { return RAY_BAD_FACE; }
    return base + step * primitive;
}

// The eight rows of a subdivided triangle contain 15,13,...,1 cells.
// Centroids and vertex order are shared with Surface::read_cutout.
fn ray_covered(mask: vec2<u32>, bary: vec2<f32>) -> bool {
    let cell = saturate(bary) * 8.;
    let y = min(7u, u32(cell.y));
    let x = min(7u - y, u32(cell.x));
    let reverse = (x + y < 7u) && dot(fract(cell), vec2(1.)) > 1.;
    let bit = y * (16u - y) + 2u * x + select(0u, 1u, reverse);
    return (mask[bit >> 5u] & (1u << (bit & 31u))) != 0u;
}

fn ray_surface(ro: vec3<f32>, rd: vec3<f32>, near_t: f32, reach: f32, shadow: bool) -> RaySurface {
    // Terminate on the first *accepted* blocker only for visibility rays.
    let flags = select(0u, RAY_FLAG_TERMINATE_ON_FIRST_HIT, shadow);
    var query: ray_query;
    rayQueryInitialize(&query, ray_objects, RayDesc(flags, 255u, near_t, reach, ro, rd));
    for (var n = 0u; n <= RAY_LEAF_LIMIT; n++) {
        if !rayQueryProceed(&query) { break; }
        // Dense or malformed geometry cannot run an unbounded candidate loop.
        if n == RAY_LEAF_LIMIT { return ray_empty(-1.); }
        let candidate = rayQueryGetCandidateIntersection(&query);
        if candidate.kind != RAY_QUERY_INTERSECTION_TRIANGLE { return ray_empty(-1.); }
        let tag = candidate.instance_custom_data;
        let row = ray_row(tag, candidate.primitive_index);
        if row == RAY_BAD_FACE || (ray_faces[tag].x & RAY_CUTOUT) == 0u { return ray_empty(-1.); }
        if ray_covered(ray_faces[row + 1u], candidate.barycentrics) {
            rayQueryConfirmIntersection(&query);
        }
    }
    let hit = rayQueryGetCommittedIntersection(&query);
    if hit.kind == RAY_QUERY_INTERSECTION_NONE { return ray_empty(0.); }
    if hit.kind != RAY_QUERY_INTERSECTION_TRIANGLE
        || !(hit.t >= near_t && hit.t <= reach) { return ray_empty(-1.); }
    if shadow { return ray_empty(hit.t); }
    let row = ray_row(hit.instance_custom_data, hit.primitive_index);
    if row == RAY_BAD_FACE { return ray_empty(-1.); }
    let face = ray_faces[row];
    let local_n = unpack4x8snorm(face.x).xyz;
    let n0 = safe_direction((local_n * hit.world_to_object).xyz);
    if !(dot(n0,n0) > .99) { return ray_empty(-1.); }
    return RaySurface(hit.t, select(n0, -n0, dot(rd, n0) > 0.), face, ray_faces[hit.instance_custom_data].y);
}

struct PtSurface {
    albedo: vec3<f32>,
    roughness: f32,
    metallic: f32,
    emission: vec3<f32>,
}

fn pt_mesh_surface(instance_tint: u32, face: vec2<u32>) -> PtSurface {
    let face_colour = unpack4x8unorm(face.y);
    let root = face_colour.xyz * unpack4x8unorm(instance_tint).xyz;
    let colour = root * root;
    // Material alpha packs 5 bits perceptual roughness and 3 bits metal.
    // A nonzero face byte takes precedence over the shared instance byte.
    let override_byte = face.x >> 24u;
    let code = select(instance_tint >> 24u, override_byte, override_byte != 0u);
    let rough = select(0.64, max(0.09, f32(code & 31u) / 31.), code != 0u);
    let metal = f32(code >> 5u) / 7.;
    let peak = max(0.0001, max(colour.r, max(colour.g, colour.b)));
    let emit = colour * ((16. * face_colour.w * face_colour.w) / peak);
    return PtSurface(colour, rough, metal, emit);
}

fn pt_f0(mat: PtSurface) -> vec3<f32> {
    return mix(vec3(0.04), mat.albedo, mat.metallic);
}

fn pt_diffuse(mat: PtSurface) -> vec3<f32> {
    return mat.albedo * (1. - mat.metallic) * (vec3(1.) - pt_f0(mat));
}

fn pt_fresnel(f0: vec3<f32>, cosine: f32) -> vec3<f32> {
    let edge = 1. - saturate(cosine);
    let square = edge * edge;
    return f0 + (vec3(1.) - f0) * (edge * square * square);
}

fn pt_smith(cosine: f32, a2: f32) -> f32 {
    let projected = sqrt(max(0., a2 + (1. - a2) * cosine * cosine));
    return (2. * cosine) / max(cosine + projected, 1e-6);
}

// The renderer stores exposed incident flux divided by pi. Multiply by
// pi * BSDF * N.L for both the solar disk and the finite-radius lights.
fn pt_response(mat: PtSurface, n: vec3<f32>, v: vec3<f32>, l: vec3<f32>) -> vec3<f32> {
    let nl = saturate(dot(n, l));
    if nl <= 0. { return vec3(0.); }
    let nv = clamp(dot(n, v), 0.0001, 1.);
    let h = safe_direction(l + v);
    let nh = saturate(dot(n, h));
    let alpha = mat.roughness * mat.roughness;
    let a2 = alpha * alpha;
    let denom = nh * nh * (a2 - 1.) + 1.;
    let spec = a2 / (denom * denom) * pt_smith(nv, a2) * pt_smith(nl, a2) / (4. * nv);
    return pt_diffuse(mat) * nl + pt_fresnel(pt_f0(mat), dot(v, h)) * spec;
}

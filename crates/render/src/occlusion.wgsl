// Щелевое затенение по вокселям: постпроцесс по глубине и нормалям
// с 5-выборочным depth+normal bilateral-сглаживанием и защитой тёмной брони / свечения
// (ADR-235, Phase 19C).
//
// Самодостаточный шейдер без импортов Bevy, без shader defs, без остатка от деления
// и без экранных производных (безопасен при раннем выходе на небе).
//
// Вход — экран **до** тонмаппинга (линейный свет), глубина и нормали
// из префасса. Выход — тот же экран с edge-preserving контактным AO,
// мягко ослабленным в глубокой тени и на ярких emissive-элементах.

struct Occlusion {
    view_from_clip: mat4x4<f32>,
    clip_from_view: mat4x4<f32>,
    view_from_world: mat4x4<f32>,
    // Радиус полусферы выборок, мировые единицы.
    radius: f32,
    // Сила затемнения, 0..1.
    strength: f32,
    // Смещение по глубине против самозатенения, мировые единицы.
    bias: f32,
    // Степень кривой: больше — тень собирается в самой щели.
    power: f32,
};

@group(0) @binding(0) var screen_tex: texture_2d<f32>;
@group(0) @binding(1) var screen_smp: sampler;
@group(0) @binding(2) var depth_tex: texture_depth_2d;
@group(0) @binding(3) var normal_tex: texture_2d<f32>;
@group(0) @binding(4) var<uniform> cfg: Occlusion;
@group(0) @binding(5) var prelight_ao_tex: texture_2d<f32>;

// Выход полноэкранной вершинной программы Bevy: тот же набор мест,
// но объявленный у себя, а не притянутый импортом.
struct In {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

struct AoTap {
    occ: f32,
    view_z: f32,
    normal_v: vec3<f32>,
    valid: f32,
};

const KERNEL: array<vec3<f32>, 16> = array<vec3<f32>, 16>(
    vec3<f32>(-0.1133, 0.0109, 0.1027),
    vec3<f32>(0.1134, 0.0966, 0.0670),
    vec3<f32>(-0.0152, 0.1240, 0.1294),
    vec3<f32>(-0.0600, -0.0867, 0.1736),
    vec3<f32>(-0.1126, -0.1795, 0.0969),
    vec3<f32>(-0.0672, -0.1522, 0.2121),
    vec3<f32>(0.1088, 0.1745, 0.2356),
    vec3<f32>(-0.2099, -0.0906, 0.2814),
    vec3<f32>(-0.0353, -0.2397, 0.3418),
    vec3<f32>(0.3027, -0.1551, 0.3416),
    vec3<f32>(0.1674, -0.0812, 0.5195),
    vec3<f32>(-0.1171, 0.3699, 0.4940),
    vec3<f32>(-0.1232, -0.5591, 0.4219),
    vec3<f32>(-0.0594, -0.7105, 0.3647),
    vec3<f32>(-0.6934, -0.5016, 0.2688),
    vec3<f32>(-0.3644, -0.7533, 0.5475),
);

fn depth_at(p: vec2<i32>, hi: vec2<i32>) -> f32 {
    return textureLoad(depth_tex, clamp(p, vec2<i32>(0, 0), hi), 0);
}

// Точка в пространстве вида по координате экрана и глубине. UV идёт
// сверху вниз, клип — снизу вверх, отсюда переворот по `y`.
fn view_pos(uv: vec2<f32>, depth: f32) -> vec3<f32> {
    let ndc = vec3<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, depth);
    let p = cfg.view_from_clip * vec4<f32>(ndc, 1.0);
    return p.xyz / p.w;
}

// Чередующийся градиентный шум: у каждого пикселя свой поворот
// набора выборок, и полосы от общего набора рассыпаются в зерно.
fn noise(p: vec2<f32>) -> f32 {
    return fract(52.9829189 * fract(0.06711056 * p.x + 0.00583715 * p.y));
}

// Оценка AO в одном пикселе `p` по стратифицированному подмножеству полусферы
// (`start, start+step, ... < 16`). Возвращает долю перекрытия, глубину вида и нормаль вида.
fn occlusion_tap(
    p_raw: vec2<i32>,
    dims: vec2<i32>,
    hi: vec2<i32>,
    start: i32,
    step: i32,
) -> AoTap {
    let p = clamp(p_raw, vec2<i32>(0, 0), hi);
    let d0 = depth_at(p, hi);
    if (d0 <= 0.0) {
        return AoTap(0.0, 0.0, vec3<f32>(0.0, 0.0, 1.0), 0.0);
    }
    let dimsf = vec2<f32>(dims);
    let pos_px = vec2<f32>(p) + vec2<f32>(0.5, 0.5);
    let uv = pos_px / dimsf;
    let pos = view_pos(uv, d0);
    // As the projected radius falls below a pixel, the hemisphere starts
    // sampling the receiver itself. The random rotation then stains even an
    // empty, sunlit cliff. Fade by screen coverage in both projection modes.
    let center_clip = cfg.clip_from_view * vec4<f32>(pos, 1.0);
    let radius_px = cfg.radius * 0.5 * abs(cfg.clip_from_view[1][1]) * dimsf.y
        / max(center_clip.w, 1e-5);
    let coverage = smoothstep(0.82, 2.85, radius_px);
    if coverage <= 0.0 {
        return AoTap(0.0, pos.z, vec3<f32>(0.0, 0.0, 1.0), 0.0);
    }
    let nw = textureLoad(normal_tex, p, 0).xyz * 2.0 - vec3<f32>(1.0, 1.0, 1.0);
    let nv = (cfg.view_from_world * vec4<f32>(nw, 0.0)).xyz;
    let nv_len2 = dot(nv, nv);
    if (nv_len2 < 1e-8) {
        return AoTap(0.0, pos.z, vec3<f32>(0.0, 0.0, 1.0), 0.0);
    }
    let n = nv * inverseSqrt(nv_len2);

    // Полусфера выборок в касательном базисе нормали, повёрнутом
    // случайно вокруг неё.
    let a = noise(pos_px) * 6.2831853;
    let rv = vec3<f32>(cos(a), sin(a), 0.0);
    var t = rv - n * dot(rv, n);
    if (dot(t, t) < 1e-4) {
        t = vec3<f32>(0.0, 0.0, 1.0) - n * n.z;
    }
    t *= inverseSqrt(max(dot(t, t), 1e-10));
    let b = cross(n, t);

    let inv_radius = 1.0 / max(cfg.radius, 0.001);
    var occ = 0.0;
    var valid = 0.0;
    for (var i = start; i < 16; i = i + step) {
        let k = KERNEL[i];
        let s = pos + (t * k.x + b * k.y + n * k.z) * cfg.radius;
        let c = cfg.clip_from_view * vec4<f32>(s, 1.0);
        if (c.w <= 1e-5) {
            continue;
        }
        let ndc = c.xy / c.w;
        let suv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
        let sp = vec2<i32>(floor(suv * dimsf));
        if (sp.x < 0 || sp.y < 0 || sp.x > hi.x || sp.y > hi.y) {
            continue;
        }
        valid += 1.0; // Sky is open, off-screen samples are unknown.
        // Count an unresolved direction as open. Its quantised depth can
        // never establish the presence of a second surface.
        if all(sp == p) { continue; }
        let ds = depth_at(sp, hi);
        if (ds <= 0.0) {
            continue;
        }
        let scene_z = view_pos(suv, ds).z;
        // Ось вида смотрит в −Z: сцена ближе камеры, чем точка выборки,
        // когда её `z` больше. Жёсткий диапазон гасит тёмные ореолы вокруг
        // силуэтов танков и сохраняет чёткий контакт в щелях под траками и стенами.
        if (scene_z - s.z > cfg.bias) {
            let range_ratio = abs(pos.z - scene_z) * inv_radius;
            let range_w = 1.0 - smoothstep(0.35, 1.55, range_ratio);
            occ = occ + range_w;
        }
    }
    return AoTap(coverage * occ / max(valid, 1.0), pos.z, n, 1.0);
}

fn bilateral_weight(center: AoTap, nb: AoTap, depth_tol: f32) -> f32 {
    if (nb.valid < 0.5) {
        return 0.0;
    }
    let w_depth = 1.0 - smoothstep(0.0, depth_tol, abs(center.view_z - nb.view_z));
    let w_norm = smoothstep(0.72, 0.96, max(0.0, dot(center.normal_v, nb.normal_v)));
    return w_depth * w_norm;
}

// Jimenez 2016 multi-bounce ambient occlusion approximation (prevents dark colored
// materials from crushing to muddy grey in crevices).
fn gtao_multibounce(visibility: f32, albedo: vec3<f32>) -> vec3<f32> {
    let a = 2.0404 * albedo - vec3<f32>(0.3324);
    let b = -4.7951 * albedo + vec3<f32>(0.6417);
    let c = 2.7552 * albedo + vec3<f32>(0.6903);
    let x = vec3<f32>(visibility);
    return max(x, ((x * a + b) * x + c) * x);
}

// Lagarde & Rousiers 2014 specular occlusion (keeps highlights & grazing metallic
// edges crisp while grounding shadowed contact crevices).
fn lagarde_spec_occlusion(ndotv: f32, ao: f32, roughness: f32) -> f32 {
    return clamp(pow(ndotv + ao, exp2(-16.0 * roughness - 1.0)) - 1.0 + ao, 0.0, 1.0);
}

@fragment
fn fragment(in: In) -> @location(0) vec4<f32> {
    // Sample in uniform control flow before any sky early-out.
    let colour = textureSample(screen_tex, screen_smp, in.uv);
    let dims = vec2<i32>(textureDimensions(screen_tex));
    let hi = dims - vec2<i32>(1, 1);
    let p = clamp(vec2<i32>(floor(in.position.xy)), vec2<i32>(0, 0), hi);
    if (depth_at(p, hi) <= 0.0) {
        return colour;
    }

    // Fast path: consume already-computed pre-lighting XeGTAO + bent-normal + 8-step
    // contact shadow in 1 single fetch instead of 24 uncached depth/normal loads.
    let ao_dims = vec2<i32>(textureDimensions(prelight_ao_tex));
    if (ao_dims.x > 1 && ao_dims.y > 1) {
        let ao_p = clamp(p, vec2<i32>(0, 0), ao_dims - vec2<i32>(1, 1));
        let prelight = textureLoad(prelight_ao_tex, ao_p, 0);
        let ao = clamp(prelight.z, 0.0, 1.0);
        let contact_sun = clamp(prelight.w, 0.0, 1.0);
        if (ao >= 0.999 && contact_sun >= 0.999) {
            return colour;
        }
        let peak = max(colour.r, max(colour.g, colour.b));
        let luma = dot(colour.rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
        let hdr_protect = 1.0 - smoothstep(0.95, 2.05, peak);
        let crevice_t = 1.0 - smoothstep(0.45, 0.65, ao);
        let shadow_floor = mix(0.32, 0.58, crevice_t);
        let shadow_protect = mix(shadow_floor, 1.0, smoothstep(0.018, 0.11, luma));
        let eff_strength = cfg.strength * hdr_protect * shadow_protect;

        let shaped_ao = pow(max(ao, 1e-5), cfg.power);
        let est_albedo = clamp(colour.rgb / max(luma, 0.25) * 0.35, vec3<f32>(0.04), vec3<f32>(0.85));
        let diff_occ = gtao_multibounce(shaped_ao, est_albedo);
        let spec_occ = lagarde_spec_occlusion(0.55, shaped_ao, 0.42);
        let spec_share = smoothstep(0.35, 1.15, peak);
        let combined_ao = mix(diff_occ, vec3<f32>(spec_occ), spec_share * 0.65);
        let k_ao = mix(vec3<f32>(1.0), combined_ao, eff_strength);

        // Apply pre-computed 8-step sun contact shadow strictly on sunlit receivers
        // without crushing deep ambient shadow regions or bright specular glints.
        let sun_lit = smoothstep(0.06, 0.22, luma) * hdr_protect;
        let k_contact = mix(1.0, 0.64 + 0.36 * contact_sun, sun_lit * cfg.strength);
        return vec4<f32>(colour.rgb * k_ao * k_contact, colour.a);
    }

    // Fallback for standalone viewers without GasPlugin / prelight_ao_contact.
    let center = occlusion_tap(p, dims, hi, 0, 2);
    if (center.valid < 0.5) {
        return colour;
    }

    let depth_tol = max(0.30, cfg.radius * 0.28);
    let n_l = occlusion_tap(p + vec2<i32>(-1, 0), dims, hi, 1, 4);
    let n_r = occlusion_tap(p + vec2<i32>(1, 0), dims, hi, 3, 4);
    let n_u = occlusion_tap(p + vec2<i32>(0, -1), dims, hi, 0, 4);
    let n_d = occlusion_tap(p + vec2<i32>(0, 1), dims, hi, 2, 4);

    let wl = bilateral_weight(center, n_l, depth_tol);
    let wr = bilateral_weight(center, n_r, depth_tol);
    let wu = bilateral_weight(center, n_u, depth_tol);
    let wd = bilateral_weight(center, n_d, depth_tol);

    let w_center = 1.6;
    let occ_sum = w_center * center.occ + wl * n_l.occ + wr * n_r.occ + wu * n_u.occ + wd * n_d.occ;
    let w_sum = w_center + wl + wr + wu + wd;
    let ao = clamp(1.0 - occ_sum / w_sum, 0.0, 1.0);

    let peak = max(colour.r, max(colour.g, colour.b));
    let luma = dot(colour.rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
    let hdr_protect = 1.0 - smoothstep(0.95, 2.05, peak);
    let crevice_t = 1.0 - smoothstep(0.45, 0.65, ao);
    let shadow_floor = mix(0.32, 0.58, crevice_t);
    let shadow_protect = mix(shadow_floor, 1.0, smoothstep(0.018, 0.11, luma));
    let eff_strength = cfg.strength * hdr_protect * shadow_protect;

    let k = mix(1.0, pow(max(ao, 1e-5), cfg.power), eff_strength);
    return vec4<f32>(colour.rgb * k, colour.a);
}

//! Small CPU witnesses for the shader contracts. The full assembly is
//! parsed and validated in the gas shader tests, including the half passes.
const DRAW: &str = include_str!("../gas_draw.wgsl");
const HALF: &str = include_str!("../gas_plume_half.wgsl");
const STEPS: &str = include_str!("../gas_plume_sampling.wgsl");
const SURFACE: &str = include_str!("../gas_surf_half.wgsl");
const SAMPLE: &str = include_str!("../gas_sampling.wgsl");
const ENERGY: &str = include_str!("../energy.wgsl");

#[test]
fn bright_plume_uses_one_integration_grid_on_both_sides_of_the_depth_edge() {
    // At edges the fallback runs on each full pixel instead of one lane of a
    // 2x2 quad. It must start on the same phase of the same volume.
    assert!(STEPS.contains("vec2<u32>(px)>>vec2(1u)"));
    assert!(STEPS.contains("span/148."));
    for shader in [DRAW, HALF] {
        assert!(shader.contains("plume_steps("));
        assert!(shader.contains("sampling.x") && shader.contains("sampling.y"));
    }
    let phase = |x: u32, y: u32| {
        let v = (x >> 1) as f32 * 0.06711056 + (y >> 1) as f32 * 0.00583715;
        (52.982_918 * v.fract()).fract()
    };
    for y in [0, 3, 409, 539, 1079] {
        for x in [0, 7, 443, 959, 1919] {
            let at = phase(2 * x, 2 * y);
            assert!((0.0..1.0).contains(&at));
            assert_ne!(at, phase(2 * x + 2, 2 * y));
            for dy in 0..=1 {
                for dx in 0..=1 {
                    assert_eq!(at, phase(2 * x + dx, 2 * y + dy));
                }
            }
        }
    }
    assert!(SAMPLE.contains("world_pos.y-source_xyz.y"));
    assert!(!SAMPLE.contains("50.0,world_pos.y)"));
}

#[test]
fn local_flash_visibility_can_cross_a_window_or_stop_before_a_blocker() {
    assert!(SAMPLE.contains("fn impact_visible("));
    assert!(SAMPLE.contains("trace_local(ro,rd,near_len,true,actors)"));
    assert!(SAMPLE.contains("trace_shadow_voxel(ro+rd*near_len,rd,limit-near_len,actors)"));
    assert!(SAMPLE.contains("local_contains_safe(ro+rd*near_len)"));
    assert!(SURFACE.contains("impact_visible("));
    assert!(
        DRAW.contains("impact_visible(origin") && DRAW.contains("impact_visible(pos+ground.normal")
    );
    for limit in [0.01_f32, 3., 9., 9.1, 142.] {
        for dy in [0_f32, 0.12, -0.5, 1.] {
            let s = ((dy.abs() - 0.15) / 0.65).clamp(0., 1.);
            let near = limit.min(9. - 5. * s * s * (3. - 2. * s));
            assert!(near > 0. && near <= limit);
            assert!(near <= 9.);
            if limit <= 4. {
                assert_eq!(near, limit);
            }
        }
    }
}

#[test]
fn short_emitters_stay_on_the_fitted_floor_and_large_flashes_keep_their_budget() {
    assert!(DRAW.contains("length(ray)-0.02),false,e.weapon.z<=32.)"));
    assert!(SAMPLE.contains("select(min(limit,contact),limit,compact)"));
    assert!(SAMPLE.contains("if !local_contains_safe(ro+rd*near_len)"));
    assert!(SURFACE.contains("length(delta) - 5.0), true, false)"));
    // The classification is constant across the whole pool of light.
    // The origin can move by up to 0.12 dm along the receiver normal.
    for range in [11_f32, 27., 32., 32.01, 61.75, 95.] {
        for s in 1..=64 {
            let at = range * s as f32 / 64.;
            let limit = (at + 0.12 - 0.02).max(0.);
            let fit = if range <= 32. { limit } else { limit.min(9.) };
            assert!(fit <= 32.11);
            if range <= 32. {
                assert_eq!(fit, limit);
            } else {
                assert!(fit <= 9.);
            }
        }
    }
}

#[test]
fn ash_can_completely_bury_a_tall_grass_sample_but_preserves_the_lip() {
    assert!(DRAW.contains("let soil=code==1u || code==7u || code==8u;"));
    assert!(DRAW.contains("soil && p.survey_grid.x>0. && p.world_quality.x>.5"));
    assert!(DRAW.contains("smoothstep(.42,.92,stamps.blast_fracture)"));
    assert!(DRAW.contains("samp=lerp_layer(samp,ash,max(a,buried))"));
    // A tall texel in the old turf previously dominated low ash
    // even under a full-depth layer of ejecta.
    let blend = |cover: f32, soil: bool| {
        let w = 0.78 * cover;
        let a = 0.94 + (1. - w);
        let b = 0.10 + w;
        let floor = a.max(b) - 0.16;
        let wa = (a - floor).max(0.);
        let wb = (b - floor).max(0.);
        let t = ((cover - 0.42) / 0.5).clamp(0., 1.);
        let buried = if soil { t * t * (3. - 2. * t) } else { 0. };
        (wb / (wa + wb)).max(buried)
    };
    assert_eq!(blend(1., false), 0.);
    assert_eq!(blend(0.42, true), 0.);
    assert_eq!(blend(0.92, true), 1.);
    for i in 1..=100 {
        let q = i as f32 / 100.;
        assert!(blend(q, true) >= blend(q - 0.01, true));
    }
}

#[test]
fn continuous_bowl_fit_keeps_the_gradient_of_a_slope_beneath_short_terraces() {
    // At every fractional phase, the projected local tent has zero
    // first moment. It also annihilates the period-2 and period-4
    // displacement of pressure sampling without biasing a tilted plane.
    for phase in 0..=32 {
        let f = phase as f32 / 32.;
        let mut moments = [0.; 5];
        for i in 0..8 {
            let x = i as f32 - 3. - f;
            let w = 4. - x.abs();
            let y = 2. + 0.5 * x + [0.8, 0.2, -0.5, -0.3][i % 4];
            for (dst, m) in moments.iter_mut().zip([1., x, x * x, y, x * y]) {
                *dst += w * m;
            }
        }
        let [total, x, xx, y, xy] = moments;
        assert_eq!(total, 16.);
        assert_eq!(x, 0.);
        assert!((y / total - 2.05).abs() < 0.00001);
        assert!((xy / xx - 0.5).abs() < 0.00001);
    }
    assert!(DRAW.contains("let w=vec2(4.)-abs(delta)"));
    assert!(DRAW.contains("let residual=b.z-dot(slope,b.xy)"));
    assert!(DRAW.contains("mix(local,floor_fit.xyz,floor_fit.w)"));
    assert!(DRAW.contains("let floor_fit=cut_floor(pos)"));
}

#[test]
fn a_moving_lip_tracks_the_orientation_of_solids_and_ignores_the_pressure_beat() {
    // Orientation witnesses for the compact support kernel in cut_receiver.
    // The true slope below is 0 or 1. The pressure face still contains
    // individual steps one or two cells tall. No column heights are needed.
    fn estimate(f: [f32; 3], inside: impl Fn(f32, f32, f32, i32) -> bool) -> ([f32; 3], f32) {
        let mut g = [0_f32; 3];
        for k in 0..6 {
            for j in 0..6 {
                for i in 0..6 {
                    let [x, y, z] = [i, j, k].map(|i| i as f32 - 2.);
                    let (x, y, z) = (x - f[0], y - f[1], z - f[2]);
                    let w = 9. - x * x - y * y - z * z;
                    if w <= 0. {
                        continue;
                    }
                    let s = w * w * if inside(x, y, z, i) { -0.5 } else { 0.5 };
                    for (dst, d) in g.iter_mut().zip([x, y, z]) {
                        *dst += s * d;
                    }
                }
            }
        }
        let n = g.iter().map(|x| x * x).sum::<f32>().sqrt();
        (g.map(|x| x / n.max(1e-8)), n)
    }
    for fx in [0., 0.16, 0.51, 0.73, 1.] {
        for fy in [0., 0.1, 0.5, 0.75] {
            for fz in [0.1, 0.3, 0.5] {
                let f = [fx, fy, fz];
                // Uniform occupancy must never invent a surface.
                assert!(estimate(f, |_, _, _, _| true).1 < 10.);
                let (flat, n) = estimate(f, |_, y, _, _| y < 0.);
                assert!(n > 750. && flat[1] > 0.9999);
                let (ridge, n) = estimate(f, |_, y, _, i| y < if i % 2 == 0 { -0.7 } else { 0.7 });
                assert!(n > 500. && ridge[1] > 0.99);
                // Assign any cell centre on the ideal plane to solid,
                // independent of rounding order at different offsets.
                let (incline, n) = estimate(f, |x, y, z, _| ((x + z - y) * 1000.).round() >= 0.);
                let alignment = (incline[1] - incline[0] - incline[2]) / 3_f32.sqrt();
                assert!(n > 750. && alignment > 0.999);
                let (wall, n) = estimate(f, |x, _, _, _| x > 0.);
                assert!(n > 750. && wall[0] < -0.9999);
            }
        }
    }
    assert!(DRAW.contains("shade_geo=cut_receiver(pos,shade_geo,scar)"));
    assert!(DRAW.contains("let w=radius2-t*t"));
    assert!(DRAW.contains("m!=15u && !natural_ground(m)"));
    assert!(DRAW.contains("smoothstep(100.,390.,length(gradient))"));
    assert!(DRAW.contains("trace_ground_sun_hier(pos+shade_geo*bias,sun,240.)"));
    assert!(DRAW.contains("if hit.material==0u {sun_vis=max(sun_vis,disagree*cut_light);}"));
}

#[test]
fn cold_front_is_world_locked_and_clipped_to_the_depth_limit() {
    let chord = |along: f32, radius: f32, distance: f32, limit: f32| {
        let h = radius * radius - distance * distance;
        if h <= 0. {
            return 0.;
        }
        let enter = (along - h.sqrt()).max(0.);
        let leave = (along + h.sqrt()).min(limit);
        (leave - enter).max(0.)
    };
    assert_eq!(chord(90., 12., 0., 70.), 0.); // foreground cover
    assert_eq!(chord(90., 12., 0., 80.), 2.); // partial front
    assert_eq!(chord(90., 12., 0., 200.), 24.);
    assert_eq!(chord(-90., 12., 0., 200.), 0.);
    assert_eq!(chord(0., 12., 0., 200.), 12.);
    assert_eq!(chord(90., 12., 12., 200.), 0.);
    assert!(ENERGY.contains("let leave=min(limit,along+sqrt(h))"));
    assert!(ENERGY.contains("anni_front(ro,rd,centre,limit,age)"));
    assert!(ENERGY.contains("let key=vec3<i32>(floor(centre*2.0))"));
    assert!(!ENERGY.contains("let u_ring="));
}

#[test]
fn cool_grains_require_residue_instead_of_setting_a_whole_pressure_ring_aglow() {
    assert!(DRAW.contains("residue=max(stamps.blast_fracture,stamps.scorch_matte)"));
    assert!(DRAW.contains("1.-max(wet,immersion)"));
    assert!(DRAW.contains("r<front.w && residue>.05"));
    assert!(!DRAW.contains("coal+0.07*vein"));
    assert!(DRAW.contains("age<2.6"));
}

#[test]
fn the_solar_disk_resolve_is_normalized_and_rejects_other_receivers() {
    // At the two-pixel pitch, test all four phases of a checkerboard.
    // Box weighting can shift the edge, so also check a constant signal.
    for y in [0_f32, 0.5] {
        for x in [0_f32, 0.5] {
            let mut weight = 0.;
            let mut sum = [0.; 2];
            for j in -1..=2 {
                for i in -1..=2 {
                    let kernel = |v: f32| (1. - 0.25 * v * v).max(0.).powi(2);
                    let w = kernel(i as f32 - x) * kernel(j as f32 - y);
                    weight += w;
                    sum[0] += 0.6 * w;
                    if (i + j) & 1 == 0 {
                        sum[1] += w;
                    }
                }
            }
            assert!(weight > 2.4);
            assert!((sum[0] / weight - 0.6).abs() < 1e-5);
            assert!((sum[1] / weight - 0.5).abs() < 0.005);
        }
    }
    assert!(DRAW.contains("light<.95 || u32(round(textureLoad(gi_field,halfpos,1,0).w))!=m"));
    assert!(DRAW.contains("dot(original,sun)<= -.08 || dot(original,n)<.38"));
    assert!(DRAW.contains("smoothstep(.38,1.35,along/extent)"));
    assert!(DRAW.contains("var soften=cut_light;"));
    assert!(DRAW.contains("sun_vis=mix(sun_vis,disk,soften)"));
    assert!(DRAW.contains("if soften<=.01 && use_survey>.01"));
    assert!(DRAW.contains("sun_transition(px,full_dims,sun_vis)"));
}

#[test]
fn clipped_scarp_preserves_the_tangent_when_one_row_is_outside_the_window() {
    // At phases where three rows still provide a full fit, clipping
    // the fourth row may change the mean but must not tilt the wall.
    for phase in 0..=32 {
        let f = phase as f64 / 32.;
        let mut moments = [0.; 9];
        for i in 0..4 {
            for j in 1..4 {
                let x = i as f64 - 1. - f;
                let z = j as f64 - 1. - f;
                let w = (2. - x.abs()) * (2. - z.abs());
                let h = 2. * x + 5. * z - 0.1;
                for (m, q) in
                    moments
                        .iter_mut()
                        .zip([1., x, z, h, x * x, x * z, z * z, h * x, h * z])
                {
                    *m += w * q;
                }
            }
        }
        let [w, x, z, h, xx, xz, zz, hx, hz] = moments;
        assert!(w >= 11.);
        let a = (xx - x * x / w) / w;
        let b = (xz - x * z / w) / w;
        let c = (zz - z * z / w) / w;
        let dx = (hx - h * x / w) / w;
        let dz = (hz - h * z / w) / w;
        let det = a * c - b * b;
        assert!(det > 0.046);
        assert!(((dx * c - dz * b) / det - 2.).abs() < 1e-8);
        assert!(((dz * a - dx * b) / det - 5.).abs() < 1e-8);
    }
    assert!(DRAW.contains("if code>=0x100000u {return vec4(0.);}"));
    assert!(DRAW.contains("relief_plane(first,second,cross_h,true)"));
    assert!(DRAW.contains("relief_plane(first,second,cross_h,false)"));
    assert!(DRAW.contains("cut_light<=.01 && use_survey>.01"));
    assert!(DRAW.contains("all(pos.xz>=p.terrain_origin.xz)"));
    assert!(DRAW.contains("all(pos.xz<p.terrain_origin.xz+p.terrain.xz)"));
    assert!(DRAW.contains("min(abs(from_floor),abs(p.terrain.y-from_floor))"));
    // Both representations may own a fragment at the handoff. No
    // discontinuity in shading support at either vertical clip face.
    let support = |dy: f32| {
        let d = dy.abs().min((192. - dy).abs());
        let t = ((d - 10.) / 18.).clamp(0., 1.);
        1. - t * t * (3. - 2. * t)
    };
    for edge in [0., 192.] {
        for step in 0..=120 {
            let d = step as f32 * 0.25;
            assert_eq!(support(edge + d), support(edge - d));
            if d <= 10. {
                assert_eq!(support(edge - d), 1.);
            } else if d >= 28. {
                assert_eq!(support(edge - d), 0.);
            }
        }
    }
    assert!(DRAW.contains("!overview_only() && all(pos.xz>="));
    assert!(DRAW.contains("if (w.x&65535u)!=0u {return vec4(0.);}"));
    assert!(DRAW.contains("!distant_natural(w.y&15u) || !distant_natural((w.y>>4u)&15u)"));
    assert!(DRAW.contains("(w.y&0x7f000000u)!=0u"));
    let common = include_str!("../terrain_common.wgsl");
    let surface = include_str!("../terrain_surface.wgsl");
    let probes = include_str!("../radiance_cache_update.wgsl");
    assert_eq!(common.matches("return !overview_only() &&").count(), 2);
    for ray in [common, surface, probes] {
        assert!(ray.contains("if overview_only() {return TerrainHit(")
            || ray.contains("if overview_only() {\n        return RcRayHit("));
    }
}

#[test]
fn cut_rake_preserves_terraced_inclines_without_rounding_a_high_drop() {
    // 8 x 8 complete tent, phase half a cell. Test columns are constant in Z.
    // The pressure grid leaves a two-cell staircase on the inclined surface.
    fn trust(h: impl Fn(f64) -> f64) -> (f64, f64) {
        let mut xx = 0.;
        let mut xy = 0.;
        let mut yy = 0.;
        for i in 0..8 {
            let x = f64::from(i) - 3.5;
            let w = (4. - x.abs()) / 16.;
            let y = h(x);
            xx += w * x * x;
            xy += w * x * y;
            yy += w * y * y;
        }
        let s = xy / xx;
        let up = 1. / (1. + s * s).sqrt();
        let residual = yy - s * xy;
        let smooth = |a: f64, b: f64, x: f64| {
            let t = ((x - a) / (b - a)).clamp(0., 1.);
            t * t * (3. - 2. * t)
        };
        let floor = smooth(0.59, 0.79, up) * (1. - smooth(0.97, 2.12, residual));
        let rake = smooth(0.39, 0.565, up)
            * (1. - smooth(0.28, 0.66, residual * up * up));
        (floor, floor.max(rake))
    }
    assert_eq!(trust(|_| 0.), (1., 1.));
    for direction in [-1., 1.] {
        let (old, new) = trust(|x| direction * 2. * (0.75 * x).round());
        assert_eq!(old, 0.);
        assert!(new > 0.98);
        for step in [6., 8., 10., 16.] {
            assert_eq!(trust(|x| direction * step * 0.5 * x.signum()), (0., 0.));
        }
    }
    assert!(DRAW.contains("smoothstep(.28,.66,residual*fit.y*fit.y)"));
    assert!(DRAW.contains("max(floor_w,rake)"));
}

#[test]
fn cut_burial_uses_the_original_cap_and_not_the_last_hit_or_the_ash_radius() {
    let local = |top: u32, loss: u32, y: i32| {
        let packed = top | (6 << 16) | (u32::from(loss > 0) << 20) | (loss << 21);
        let dy = y - (packed & 65535) as i32;
        ((packed >> 21) as i32 - dy).max(0)
    };
    // The cap was at 112 before a cut to 100 and another to 92.
    for y in [112, 109, 104, 100] {
        assert_eq!(local(100, 12, y), local(92, 20, y));
        assert_eq!(local(92, 20, y), 112 - y);
    }
    assert_eq!(local(92, 20, 92), 20);
    assert_eq!(local(92, 20, 113), 0);
    assert!(DRAW.contains("lost+=select(scar,w,through)*falloff*max(0.,f32(col>>21u)-dy)"));
    assert!(DRAW.contains("lost/max(.5,covered)"));
    assert!(DRAW.contains("if fade<.005 || ore_material(code) || !natural_ground(code)"));
    assert!(DRAW.contains("burial>.01 && cut_light>.01 && !submerged"));
}

#[test]
fn cut_tangent_never_uses_a_parked_window_or_a_single_excavated_row() {
    let receiver = DRAW.split_once("fn cut_receiver(").unwrap().1;
    assert!(receiver.find("if !local_contains(pos)").unwrap()
        < receiver.find("cut_floor(pos)").unwrap());
    let fit = DRAW.split_once("fn open_cut_tangent(").unwrap().1
        .split_once("fn cut_receiver(").unwrap().0;
    assert!(!fit.contains("bricks[") && !fit.contains("packed_material("));
    assert!(fit.contains("p.distant_bounds.y<=255."));
    assert!(fit.contains("(w.y&0x03000000u)!=0u"));
    assert!(fit.contains("if steps==31u {return vec4(0.);}"));
    assert!(fit.contains("(rows&(rows-1u))==0u || (cols&(cols-1u))==0u"));
    let supported = |marks: &[(u32, u32)]| {
        let rows = marks.iter().fold(0u32, |m, &(_, j)| m | (1u32 << j));
        let cols = marks.iter().fold(0u32, |m, &(i, _)| m | (1u32 << i));
        marks.len() >= 3 && rows.count_ones() > 1 && cols.count_ones() > 1
    };
    assert!(!supported(&[(0, 0), (1, 0), (2, 0)]));
    assert!(!supported(&[(0, 0), (0, 1), (0, 2)]));
    assert!(supported(&[(1, 1), (2, 1), (2, 2)]));
}

//! Light the terrain, fragments and forward materials with the same HDR sky
//! the player sees. Feed Bevy's existing irradiance and roughness filters.
//! No new light, material path or per-frame CPU image processing.
use super::{GasCamera, GasInput};
use bevy::{
    asset::RenderAssetUsages,
    camera::Exposure,
    light::{AtmosphereEnvironmentMapLight, EnvironmentMapLight, GeneratedEnvironmentMapLight},
    prelude::*,
    render::render_resource::{
        Extent3d, TextureDimension, TextureFormat, TextureUsages, TextureViewDescriptor,
        TextureViewDimension,
    },
};
use render::world_light::Mood;
use std::f32::consts::{FRAC_PI_2, TAU};

/// Face orientation from Bevy's sample_cube_dir, with the same Z inversion
/// as the PBR and terrain lookups from a right-handed world.
fn direction(face: u32, u: f32, v: f32) -> Vec3 {
    match face {
        0 => Vec3::new(1., -v, u),
        1 => Vec3::new(-1., -v, -u),
        2 => Vec3::new(u, 1., -v),
        3 => Vec3::new(u, -1., v),
        4 => Vec3::new(u, -v, -1.),
        5 => Vec3::new(-u, -v, 1.),
        _ => unreachable!(),
    }
    .normalize()
}

fn log_sky(uv: Vec2) -> Vec2 {
    const W: usize = 4096;
    const H: usize = 1024;
    let sky = render::gas::RANGE_SKY;
    let p = uv * Vec2::new(W as f32, H as f32) - Vec2::splat(0.5);
    let cell = p.floor();
    let f = p - cell;
    let row = |v: usize| {
        let at = |u: usize| {
            let i = 2 * ((v.min(H - 1) * W) + (u & (W - 1)));
            Vec2::new(sky[i] as f32, sky[i + 1] as f32)
        };
        let x = (cell.x as i32).rem_euclid(W as i32) as usize;
        at(x).lerp(at(x + 1), f.x)
    };
    row(cell.y as usize).lerp(row(cell.y as usize + 1), f.y) / 255.
}

#[derive(Clone, Copy)]
struct Dome {
    sun: Vec3,
    dusk: f32,
    altitude: f32,
}

impl Dome {
    fn new(sun: Vec3) -> Self {
        Self {
            sun,
            dusk: 1. - smooth(0.16, 0.37, sun.y),
            altitude: sun.y.clamp(0.01, 0.99).asin(),
        }
    }

    /// Match range_sky in gas_draw.wgsl up to the distant haze. The
    /// directional light owns the solar disc and its shadow map.
    fn upper(self, rd: Vec3) -> Vec3 {
        let azimuth =
            (rd.x * self.sun.z - rd.z * self.sun.x).atan2(rd.x * self.sun.x + rd.z * self.sun.z);
        let e = rd.y.clamp(0., 1.).asin();
        let k = self.altitude;
        let lat = if e > k {
            0.660 + (FRAC_PI_2 - 0.660) * (e - k) / (FRAC_PI_2 - k)
        } else {
            0.660 * e / k
        };
        let sample = log_sky(Vec2::new(
            0.59949 + azimuth / TAU,
            (1. - lat / FRAC_PI_2).clamp(0.0005, 0.9995),
        ));
        let light = (sample.x * 6. - 4.).exp2();
        let blue = ((0.505 - sample.y) * 4.5).clamp(-0.23, 1.);
        let sky = Vec3::new(1. - 0.69 * blue, 1. - 0.12 * blue, 1. + 1.33 * blue) * light;
        let tint = Vec3::new(1.08, 1.04, 1.).lerp(
            Vec3::new(1.42, 0.76, 0.57),
            self.dusk * (1. - blue.clamp(0., 1.)),
        );
        let haze = rd.dot(self.sun).clamp(0., 1.).powi(16);
        sky * tint * (1.92 - 0.79 * self.dusk) + Vec3::new(1.6, 0.58, 0.17) * self.dusk * haze
    }

    // Irradiance / pi on an unobstructed horizontal receiver. Equal-area
    // disc samples map to cosine-distributed directions on the hemisphere.
    fn up(self) -> Vec3 {
        let mut sum = Vec3::ZERO;
        for i in 0..2048 {
            let r = ((i as f32 + 0.5) / 2048.).sqrt();
            let (s, c) = (2.3999631 * i as f32).sin_cos();
            sum += self.upper(Vec3::new(c * r, (1. - r * r).sqrt(), s * r));
        }
        sum / 2048.
    }
}

/// Horizon from the same world-space lighting as the projected ground.
/// Matches the clear-sky branch of horizon_sky_radiance in gas_draw.wgsl.
/// This term is already photometric, unlike the relative HDR panorama.
fn horizon(d: Vec3, gas: &render::gas::GasParams) -> Vec3 {
    let sun = gas.sun.truncate();
    let dir = Vec3::new(d.x, 0.14, d.z).normalize();
    let sh = render::world_light::eval_sky_sh(&gas.sky_sh, dir);
    let dusk = 1. - smooth(0.16, 0.36, sun.y);
    let cos = dir.dot(sun);
    let broad = (cos * 0.5 + 0.5).clamp(0., 1.).powi(3);
    let tight = cos.max(0.).powi(8);
    let haze = Vec3::new(0.075, 0.082, 0.095).lerp(Vec3::new(0.135, 0.088, 0.062), dusk);
    let mie = (0.22 + 0.06 * dusk) * broad + (0.38 + 0.10 * dusk) * tight;
    sh * (2.12 + 0.40 * smooth(0.14, 0.45, sun.y))
        + haze
        + gas.key_rgb.truncate() * (mie * (gas.sun.w / 3.).clamp(0.35, 1.35))
}

fn smooth(low: f32, high: f32, t: f32) -> f32 {
    let x = ((t - low) / (high - low)).clamp(0., 1.);
    x * x * (3. - 2. * x)
}

/// Approximate the lower hemisphere outside local GI. A grazing ray
/// sees more inward-facing valley slopes and a ray straight down sees
/// the floor. Facing the sun, the far wall is in shade. Facing away it
/// returns sunlight to the backs of silhouettes. No second direct sun.
fn terrain(d: Vec3, sun: Vec3, key: Vec3, sky: Vec3) -> Vec3 {
    let n = Vec3::new(-d.x * 0.86, 1., -d.z * 0.86).normalize();
    let up = 0.5 + 0.5 * n.y;
    Vec3::new(0.21, 0.177, 0.141) * (key * n.dot(sun).max(0.) + sky * up)
}

#[derive(Clone, Copy)]
struct OvercastDeck {
    sun: Vec3,
    key: Vec3,
    sky_fill: Vec3,
    slate: Vec3,
    luma: f32,
    transmitted: Vec3,
}

impl OvercastDeck {
    fn new(gas: &render::gas::GasParams) -> Self {
        let sky_fill = gas.sky.truncate();
        let luma = sky_fill.dot(Vec3::new(0.2126, 0.7152, 0.0722));
        let slate = sky_fill.lerp(Vec3::new(0.95, 0.99, 1.05) * luma, 0.35);
        let key = gas.key_rgb.truncate();
        Self {
            sun: gas.sun.truncate(),
            key,
            sky_fill,
            slate,
            luma,
            transmitted: key * (gas.sun.w * 0.22),
        }
    }

    fn glow(self, cos_sun: f32, atten: f32) -> Vec3 {
        let half = (0.5 * cos_sun + 0.5).clamp(0., 1.);
        let broad = half * half;
        let core = broad * broad * half;
        self.key * (self.luma * (0.15 * broad + 0.11 * core) * atten)
    }

    fn upper(self, d: Vec3) -> Vec3 {
        let y = d.y.max(0.);
        let elev = y * (1.35 - 0.35 * y);
        let layer = 1. + 0.028 * (d.x * 1.7 + d.z * 1.3).sin() * y * (1. - 0.35 * y);
        let deck = self.slate * (1.34 + 0.54 * elev) * layer;
        let atten = 0.65 + 0.35 * smooth(0., 0.35, y);
        deck + self.glow(d.dot(self.sun).clamp(-1., 1.), atten)
    }

    fn horizon_at(self, d: Vec3) -> Vec3 {
        let h_cos = (d.x * self.sun.x + d.z * self.sun.z).clamp(-1., 1.);
        self.slate * 1.34 + self.glow(h_cos, 0.65)
    }

    fn up(self) -> Vec3 {
        let mut sum = Vec3::ZERO;
        for i in 0..2048 {
            let r = ((i as f32 + 0.5) / 2048.).sqrt();
            let (s, c) = (2.3999631 * i as f32).sin_cos();
            sum += self.upper(Vec3::new(c * r, (1. - r * r).sqrt(), s * r));
        }
        sum / 2048.
    }

    fn radiance(self, d: Vec3, sky_up: Vec3) -> Vec3 {
        if d.y >= 0. {
            return self.upper(d);
        }
        let n = Vec3::new(-d.x * 0.65, 1., -d.z * 0.65).normalize();
        let up = 0.5 + 0.5 * n.y;
        let bounce_tint = Vec3::new(0.22, 0.22, 0.21);
        let base_bounce = self.sky_fill * bounce_tint * (1.15 + 0.45 * self.sun.y.max(0.));
        let slope_return =
            bounce_tint * (sky_up * (0.38 * up) + self.transmitted * n.dot(self.sun).max(0.));
        (base_bounce + slope_return).lerp(self.horizon_at(d), 1. - smooth(0., 0.65, -d.y))
    }
}

fn empty_cubemap(size: u32) -> Image {
    let mut image = Image::new_fill(
        Extent3d {
            width: size,
            height: size,
            depth_or_array_layers: 6,
        },
        TextureDimension::D2,
        &[0; 8],
        TextureFormat::Rgba16Float,
        // The generator can request dimensions on a subsequent frame.
        RenderAssetUsages::all(),
    );
    image.texture_view_descriptor = Some(TextureViewDescriptor {
        dimension: Some(TextureViewDimension::Cube),
        ..default()
    });
    image.texture_descriptor.usage =
        TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_SRC | TextureUsages::COPY_DST;
    image
}

fn probe(size: u32, mood: Mood) -> Image {
    let mut gas = render::gas::GasParams::default();
    let sc = mood.for_site(render::look::scene(), &mut gas, true);
    // The compressed panorama has relative radiance. Convert from the
    // exposed range palette back to incident light before Bevy filtering.
    let scale = 1. / (Exposure { ev100: sc.ev100 }.exposure() * sc.sky_ibl);
    let mut image = empty_cubemap(size);
    let coordinate = |i: u32| (2. * i as f32 + 1.) / (size as f32) - 1.;
    if mood == Mood::Overcast {
        let deck = OvercastDeck::new(&gas);
        let sky_up = deck.up();
        for face in 0..6 {
            for y in 0..size {
                for x in 0..size {
                    let d = direction(face, coordinate(x), coordinate(y));
                    let v = (deck.radiance(d, sky_up) * scale)
                        .clamp(Vec3::ZERO, Vec3::splat(65504.));
                    image
                        .set_color_at_3d(x, y, face, Color::linear_rgb(v.x, v.y, v.z))
                        .unwrap();
                }
            }
        }
        return image;
    }
    let dusk = mood == Mood::Dusk;
    let sky = Dome::new(gas.sun.truncate());
    let gain = if dusk { 0.46 } else { 0.70 };
    let transmitted = gas.key_rgb.truncate() * gas.sun.w * if dusk { 0.71 } else { 0.85 };
    let sky_up = sky.up() * gain;
    for face in 0..6 {
        for y in 0..size {
            for x in 0..size {
                let d = direction(face, coordinate(x), coordinate(y));
                let radiance = if d.y < 0. {
                    // A long view across the basin tends to the air colour.
                    // Exponential attenuation leaves the nadir local.
                    let ground = terrain(d, sky.sun, transmitted, sky_up);
                    ground.lerp(horizon(d, &gas), (7. * d.y).exp())
                } else if d.y < 0.094 {
                    horizon(d, &gas).lerp(sky.upper(d) * gain, smooth(0., 0.094, d.y))
                } else {
                    sky.upper(d) * gain
                };
                let v = (radiance * scale).clamp(Vec3::ZERO, Vec3::splat(65504.));
                image
                    .set_color_at_3d(x, y, face, Color::linear_rgb(v.x, v.y, v.z))
                    .unwrap();
            }
        }
    }
    image
}

#[derive(Component)]
pub(super) struct Active {
    original: Handle<Image>,
    panorama: Handle<Image>,
    key: (Mood, u32),
}

/// The engine creates the source and the two targets on separate frames.
/// Leave both targets alone and swap only the input to the built-in filter.
/// Restore the live atmospheric source on leaving the range.
pub(super) fn synchronize(
    gas: Res<GasInput>,
    mood: Res<Mood>,
    mut commands: Commands,
    mut images: ResMut<Assets<Image>>,
    mut cameras: Query<
        (
            Entity,
            &AtmosphereEnvironmentMapLight,
            &mut GeneratedEnvironmentMapLight,
            Option<&mut EnvironmentMapLight>,
            Option<&Active>,
        ),
        With<GasCamera>,
    >,
) {
    let use_probe = match *mood {
        Mood::Golden | Mood::Dusk => gas.params.world_quality.z > 1.5,
        Mood::Overcast => gas.params.world_quality.x > 0.5,
        Mood::Legacy => false,
    };
    for (entity, sky, mut source, filtered, active) in &mut cameras {
        if use_probe {
            let key = (*mood, sky.size.x);
            if active.is_none_or(|a| a.key != key || a.panorama != source.environment_map) {
                let original = active
                    .filter(|a| a.panorama == source.environment_map)
                    .map_or_else(|| source.environment_map.clone(), |a| a.original.clone());
                let panorama = images.add(probe(key.1, key.0));
                source.environment_map = panorama.clone();
                commands.entity(entity).insert(Active {
                    original,
                    panorama,
                    key,
                });
            }
        } else if let Some(active) = active {
            if source.environment_map == active.panorama {
                source.environment_map = active.original.clone();
            }
            commands.entity(entity).remove::<Active>();
        }
        if source.intensity != sky.intensity {
            source.intensity = sky.intensity;
        }
        if let Some(mut map) = filtered {
            if map.intensity != sky.intensity {
                map.intensity = sky.intensity;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lower_hemisphere_returns_light_from_the_lit_wall_only() {
        let d = Vec3::new(0.8, -0.6, 0.);
        let sun = Vec3::new(1., 0.24, 0.).normalize();
        let other = Vec3::new(-d.x, d.y, d.z);
        let black = Vec3::ZERO;
        assert_eq!(terrain(d, sun, Vec3::ONE, black), black);
        assert!(terrain(other, sun, Vec3::ONE, black).min_element() > 0.05);
        assert_eq!(
            terrain(d, sun, black, Vec3::ONE),
            terrain(other, sun, black, Vec3::ONE)
        );
        assert_eq!(
            terrain(Vec3::NEG_Y, sun, Vec3::ONE, black),
            terrain(
                Vec3::NEG_Y,
                Vec3::new(-sun.x, sun.y, sun.z),
                Vec3::ONE,
                black
            )
        );
    }

    #[test]
    fn only_the_generated_input_changes_and_the_live_sky_is_restored() {
        let mut app = App::new();
        app.insert_resource(Mood::Golden);
        let mut gas = GasInput::default();
        gas.params.world_quality.z = 2.;
        app.insert_resource(gas);
        let mut images = Assets::<Image>::default();
        let original = images.add(Image::default());
        let target = images.add(Image::default());
        let previous = images.add(Image::default());
        app.insert_resource(images);
        let e = app
            .world_mut()
            .spawn((
                GasCamera,
                AtmosphereEnvironmentMapLight {
                    intensity: 1.96,
                    size: UVec2::splat(32),
                    ..default()
                },
                GeneratedEnvironmentMapLight {
                    environment_map: original.clone(),
                    ..default()
                },
            ))
            .id();
        app.add_systems(Update, synchronize);
        let input = |app: &App| {
            app.world()
                .get::<GeneratedEnvironmentMapLight>(e)
                .unwrap()
                .environment_map
                .clone()
        };
        app.update();
        let first = input(&app);
        assert_ne!(first, original);
        assert!(app
            .world()
            .resource::<Assets<Image>>()
            .get(&first)
            .is_some());
        // The filtered maps may appear a frame after the input.
        app.world_mut().entity_mut(e).insert(EnvironmentMapLight {
            diffuse_map: target.clone(),
            specular_map: previous.clone(),
            ..default()
        });
        app.update();
        assert_eq!(input(&app), first);
        assert_eq!(
            app.world().get::<EnvironmentMapLight>(e).unwrap().intensity,
            1.96
        );
        *app.world_mut().resource_mut::<Mood>() = Mood::Dusk;
        app.world_mut()
            .get_mut::<AtmosphereEnvironmentMapLight>(e)
            .unwrap()
            .intensity = 2.46;
        app.update();
        let second = input(&app);
        assert_ne!(second, first);
        assert_ne!(second, original);
        let filtered = app.world().get::<EnvironmentMapLight>(e).unwrap();
        assert_eq!(filtered.intensity, 2.46);
        assert_eq!(filtered.diffuse_map, target);
        assert_eq!(filtered.specular_map, previous);
        app.world_mut()
            .resource_mut::<GasInput>()
            .params
            .world_quality
            .z = 1.;
        app.update();
        assert_eq!(input(&app), original);
        assert!(app.world().get::<Active>(e).is_none());

        // Overcast synthesizes its diffused cloud-deck probe on all modern maps (`world_quality.x > 0.5`),
        // including non-PG maps (`world_quality.z == 1.0`), and restores the live sky on Legacy/exit.
        {
            let mut g = app.world_mut().resource_mut::<GasInput>();
            g.params.world_quality.x = 1.;
            g.params.world_quality.z = 1.;
        }
        *app.world_mut().resource_mut::<Mood>() = Mood::Overcast;
        app.world_mut()
            .get_mut::<AtmosphereEnvironmentMapLight>(e)
            .unwrap()
            .intensity = 2.55;
        app.update();
        let third = input(&app);
        assert_ne!(third, original);
        assert_ne!(third, first);
        assert_ne!(third, second);
        assert_eq!(
            app.world().get::<EnvironmentMapLight>(e).unwrap().intensity,
            2.55
        );

        *app.world_mut().resource_mut::<Mood>() = Mood::Legacy;
        app.world_mut()
            .resource_mut::<GasInput>()
            .params
            .world_quality
            .x = 0.;
        app.update();
        assert_eq!(input(&app), original);
        assert!(app.world().get::<Active>(e).is_none());
    }

    #[test]

    fn edges_meet_with_the_same_handedness_as_both_material_paths() {
        for t in [-1., -0.25, 0., 0.87, 1.] {
            assert_eq!(direction(0, t, -1.), direction(2, 1., -t));
            assert_eq!(direction(0, 1., t), direction(5, -1., t));
            assert_eq!(direction(4, t, 1.), direction(3, t, -1.));
            assert_eq!(direction(1, -1., t), direction(5, 1., t));
        }
        assert!((log_sky(Vec2::new(0., 0.6)) - log_sky(Vec2::new(1., 0.6))).length() < 0.0001);
    }

    #[test]
    fn cosine_integral_follows_the_palette_and_cube_is_finite() {
        for (mood, elevation, azimuth, expected) in [
            (Mood::Golden, 0.448, -1.18, Vec3::new(0.558, 0.686, 1.022)),
            (Mood::Dusk, 0.245, -0.75, Vec3::new(0.386, 0.381, 0.582)),
        ] {
            let sky = Dome::new(-Vec3::from(render::look::sun_dir_at(elevation, azimuth)));
            assert!(
                (sky.up() - expected).length() < 0.045,
                "{mood:?} {:?}",
                sky.up()
            );
            let image = probe(32, mood);
            for u in 0..6 {
                for i in 0..32 {
                    for j in 0..32 {
                        let c = image.get_color_at_3d(i, j, u).unwrap().to_linear();
                        assert!(
                            c.red > 0.
                                && c.green > 0.
                                && c.blue > 0.
                                && c.red < 65504.
                                && c.green < 65504.
                                && c.blue < 65504.
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn overcast_probe_is_finite_smooth_diffused_and_calibrated_to_sky_fill() {
        let size = 32u32;
        let mut gas = render::gas::GasParams::default();
        let sc = Mood::Overcast.for_site(render::look::scene(), &mut gas, true);
        let inv_scale = Exposure { ev100: sc.ev100 }.exposure() * sc.sky_ibl;
        let image = probe(size, Mood::Overcast);
        let luma = |v: Vec3| v.dot(Vec3::new(0.2126, 0.7152, 0.0722));
        let coordinate = |i: u32| (2. * i as f32 + 1.) / (size as f32) - 1.;
        let sample = |face: u32, x: u32, y: u32| -> Vec3 {
            let c = image.get_color_at_3d(x, y, face).unwrap().to_linear();
            assert!(
                c.red.is_finite()
                    && c.green.is_finite()
                    && c.blue.is_finite()
                    && c.red > 0.
                    && c.green > 0.
                    && c.blue > 0.
                    && c.red < 65504.
                    && c.green < 65504.
                    && c.blue < 65504.
            );
            Vec3::new(c.red, c.green, c.blue) * inv_scale
        };

        let mut upper_min = f32::INFINITY;
        let mut upper_max = 0_f32;
        let mut nadir_luma = 0_f32;
        let mut nadir_count = 0u32;
        for face in 0..6 {
            for y in 0..size {
                for x in 0..size {
                    let d = direction(face, coordinate(x), coordinate(y));
                    let rad = sample(face, x, y);
                    let lum = luma(rad);
                    if d.y >= 0.08 {
                        upper_min = upper_min.min(lum);
                        upper_max = upper_max.max(lum);
                    } else if d.y <= -0.85 {
                        nadir_luma += lum;
                        nadir_count += 1;
                    }
                    if x + 1 < size {
                        let nx = sample(face, x + 1, y);
                        assert!(
                            (rad - nx).length() < 0.08,
                            "overcast step x face={face} ({x},{y}): {rad:?} vs {nx:?}"
                        );
                    }
                    if y + 1 < size {
                        let ny = sample(face, x, y + 1);
                        assert!(
                            (rad - ny).length() < 0.08,
                            "overcast step y face={face} ({x},{y}): {rad:?} vs {ny:?}"
                        );
                    }
                }
            }
        }
        // Diffused overcast cloud deck must avoid harsh clear-sky sun-to-sky contrast.
        let upper_contrast = upper_max / upper_min.max(1e-4);
        assert!(
            upper_contrast < 1.85,
            "Overcast upper-hemisphere contrast too harsh: {upper_contrast:.3} ({upper_min:.3}..{upper_max:.3})"
        );
        let deck = OvercastDeck::new(&gas);
        let up = deck.up();
        let nadir_mean = nadir_luma / nadir_count.max(1) as f32;
        let sky_fill_luma = luma(gas.sky.truncate());
        assert!(luma(up) > sky_fill_luma && luma(up) < sky_fill_luma * 2.2);
        assert!(nadir_mean > 0.05 && nadir_mean < luma(up) * 0.55);
    }
}

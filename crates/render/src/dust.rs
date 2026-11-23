//! Пыль, дым и искры: мягкие анизотропные гауссовы сплаты рендера (`unsynced`).
//!
//! **Это декорация.** Клуб пыли ничего не весит, ни во что не попадает
//! и в состояние симуляции не входит: он читает событие или движение
//! машины и живёт своей жизнью в кадрах (`docs/13-gpu.md`: частицы —
//! рендерный режим). Границу слоёв это не задевает — рендер по-прежнему
//! только читает.
//!
//! Вместо 20-треугольных икосфер и ступенчатой лестницы материалов частицы
//! собираются в два общих буфера 4-вершинных / 2-треугольных гауссовых
//! сплатов ([`crate::splat`]), растянутых вдоль проекции скорости `vel` на
//! картинную плоскость камеры, с непрерывным затуханием прозрачности и
//! свечения без переключения материалов по кадрам.

use bevy::camera::visibility::NoFrustumCulling;
use bevy::math::Mat3;
use bevy::prelude::*;
use bevy::shader::Shader;

use crate::geom::MeshBuf;
use crate::look;
use crate::splat::{self, SplatMaterial, SplatPlugin};

/// Что за частица. Различаются не только цветом: пыль оседает,
/// дым поднимается, искра летит по параболе и гаснет.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PuffKind {
    /// Пыль из-под гусениц и от взрыва: цвета почвы, тяжёлая.
    Dust,
    /// Дым над подбитой машиной: тёмный, лёгкий, поднимается.
    Smoke,
    /// Искра: светится, летит быстро, живёт коротко.
    Spark,
}

/// Живая частица.
#[derive(Component)]
pub struct Puff {
    pub kind: PuffKind,
    pub age: u32,
    pub life: u32,
    /// Скорость в вокселях за кадр.
    pub vel: Vec3,
    /// Размер в начале и в конце жизни, в вокселях.
    pub size0: f32,
    pub size1: f32,
}

/// Источник дыма: подбитая машина дымит долго, а событие смерти
/// приходит один раз. Сущность живёт, пока не выдаст свою долю клубов.
#[derive(Component)]
pub struct Smoker {
    pub at: Vec3,
    /// Сколько клубов ещё выпустить.
    pub left: u32,
    /// Через сколько кадров следующий.
    pub wait: u32,
    /// Соль для разброса.
    pub seed: u32,
}

#[derive(Component)]
struct DustLayer(bool);

/// Общие меши батчей гауссовых сплатов и линейные цвета активного направления.
#[derive(Resource)]
pub struct DustArt {
    blend_mesh: Handle<Mesh>,
    add_mesh: Handle<Mesh>,
    dust_linear: [f32; 4],
    dust_alpha: f32,
    smoke_linear: [f32; 4],
    smoke_alpha: f32,
}

/// Фасад пакетных выбросов частиц (`unsynced`).
pub struct Dust;

impl Dust {
    /// Выброс мягких анизотропных сплатов пыли и искр вокруг воронки радиуса `r`.
    pub fn burst(commands: &mut Commands, art: &DustArt, at: Vec3, r: f32, key: (i32, i32, i32)) {
        blast_dust(commands, art, at, r, key);
    }
}

/// Частицы: батчи гауссовых сплатов и система старения.
pub struct DustPlugin;

impl Plugin for DustPlugin {
    fn build(&self, app: &mut App) {
        if app.world().contains_resource::<Assets<Shader>>() {
            if !app.is_plugin_added::<SplatPlugin>() {
                app.add_plugins(SplatPlugin);
            }
        } else {
            app.init_resource::<Assets<Mesh>>()
                .init_resource::<Assets<SplatMaterial>>();
        }
        app.add_systems(Startup, setup).add_systems(Update, age);
    }
}

fn setup(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<SplatMaterial>>,
) {
    let d = look::dust();
    let blend_mesh = meshes.add(splat::splat_mesh(MeshBuf::default()));
    let add_mesh = meshes.add(splat::splat_mesh(MeshBuf::default()));
    let blend_mat = materials.add(SplatMaterial::blend(LinearRgba::WHITE));
    let add_mat = materials.add(SplatMaterial::additive(LinearRgba::WHITE, 0.30));

    for (additive, handle, mat) in [(false, blend_mesh.clone(), blend_mat), (true, add_mesh.clone(), add_mat)] {
        commands.spawn((
            Mesh3d(handle),
            MeshMaterial3d(mat),
            Transform::IDENTITY,
            NoFrustumCulling,
            DustLayer(additive),
            Visibility::Hidden,
            bevy::light::NotShadowCaster,
        ));
    }

    commands.insert_resource(DustArt {
        blend_mesh,
        add_mesh,
        dust_linear: look::to_linear(d.dust_srgb),
        dust_alpha: d.dust_alpha,
        smoke_linear: look::to_linear(d.smoke_srgb),
        smoke_alpha: d.smoke_alpha,
    });
}

/// Целое из трёх координат и номера — для разброса.
///
/// Свой хеш, а не `rand`: два прогона одной сцены обязаны дать
/// одинаковый снимок. В хеш состояния это не входит и входить
/// не может — рендер его не считает.
pub fn hash(x: i32, y: i32, z: i32, k: u32) -> u32 {
    let mut h = 0x9E37_79B9u32;
    for v in [x as u32, y as u32, z as u32, k] {
        h ^= v.wrapping_mul(0x85EB_CA6B);
        h = h.rotate_left(13).wrapping_mul(0xC2B2_AE35);
    }
    h ^= h >> 16;
    h
}

/// Дробь `0..1` из хеша.
pub fn frac(h: u32) -> f32 {
    (h & 0xFF_FFFF) as f32 / 16_777_216.0
}

/// Дробь `−1..1` из хеша.
fn signed(h: u32) -> f32 {
    frac(h) * 2.0 - 1.0
}

/// Один клуб.
#[allow(clippy::too_many_arguments)]
pub fn puff(
    commands: &mut Commands,
    _art: &DustArt,
    kind: PuffKind,
    at: Vec3,
    vel: Vec3,
    size0: f32,
    size1: f32,
    life: u32,
) {
    commands.spawn((
        Transform::from_translation(at).with_scale(Vec3::splat(size0.max(0.01))),
        Puff {
            kind,
            age: 0,
            life: life.max(1),
            vel,
            size0,
            size1,
        },
    ));
}

/// Пыль из-под машины, которая едет.
///
/// `at` — положение машины, `back` — единичный вектор **против** хода,
/// `len` — длина машины в вокселях: клуб рождается за кормой
/// и разлетается в стороны шириной с машину.
pub fn track_dust(
    commands: &mut Commands,
    art: &DustArt,
    at: Vec3,
    back: Vec3,
    len: f32,
    seed: u32,
) {
    let d = look::dust();
    let side = Vec3::new(-back.z, 0.0, back.x);
    let h = hash(at.x as i32, at.z as i32, len as i32, seed);
    let s = signed(h >> 3) * len * 0.25;
    let p = at + back * (len * 0.45) + side * s + Vec3::Y * (len * 0.04);
    // Клуб отстаёт от машины и чуть поднимается: пыль поднята
    // и оседает, а не висит.
    let vel = back * (len * d.dust_drift)
        + Vec3::Y * (len * d.dust_rise)
        + side * (signed(h >> 9) * len * 0.004);
    puff(
        commands,
        art,
        PuffKind::Dust,
        p,
        vel,
        len * d.dust_size.0,
        len * d.dust_size.1,
        d.dust_frames,
    );
}

/// Пыль от взрыва: несколько клубов вокруг воронки радиуса `r`.
pub fn blast_dust(commands: &mut Commands, art: &DustArt, at: Vec3, r: f32, key: (i32, i32, i32)) {
    let d = look::dust();
    for k in 0..d.blast_puffs {
        let h = hash(key.0, key.1, key.2, 0x0D00 + k as u32);
        let ang = frac(h) * core::f32::consts::TAU;
        let out = 0.3 + 0.5 * frac(h >> 7);
        let dir = Vec3::new(ang.cos() * out, 0.6 + 0.6 * frac(h >> 13), ang.sin() * out);
        let vel = dir * (r * d.blast_speed);
        puff(
            commands,
            art,
            PuffKind::Dust,
            at + dir * (r * 0.4),
            vel,
            r * d.blast_size.0,
            r * d.blast_size.1,
            d.dust_frames + d.dust_frames / 2,
        );
    }
    sparks(commands, art, at, r.sqrt().max(1.0), key, d.blast_sparks);
}

/// Искры из точки: `n` анизотропных сплатов разлетаются веером и падают.
pub fn sparks(
    commands: &mut Commands,
    art: &DustArt,
    at: Vec3,
    scale: f32,
    key: (i32, i32, i32),
    n: usize,
) {
    let d = look::dust();
    for k in 0..n {
        let h = hash(key.0, key.1, key.2, 0x5A00 + k as u32);
        let ang = frac(h) * core::f32::consts::TAU;
        let up = 0.3 + 0.9 * frac(h >> 11);
        let vel = Vec3::new(ang.cos(), up, ang.sin()).normalize()
            * (d.spark_speed * scale * (0.6 + 0.6 * frac(h >> 17)));
        puff(
            commands,
            art,
            PuffKind::Spark,
            at,
            vel,
            d.spark_size * scale,
            d.spark_size * scale * 0.4,
            d.spark_frames,
        );
    }
}

/// Подбитая машина дымит: источник, который выпускает клубы по одному.
pub fn wreck_smoke(commands: &mut Commands, at: Vec3, key: (i32, i32, i32)) {
    let d = look::dust();
    commands.spawn(Smoker {
        at,
        left: d.smoke_puffs,
        wait: 0,
        seed: hash(key.0, key.1, key.2, 0x5E0),
    });
}

fn puff_stretch(kind: PuffKind) -> (f32, f32) {
    match kind {
        PuffKind::Dust => (3.2, 2.4),
        PuffKind::Smoke => (2.4, 2.0),
        PuffKind::Spark => (2.8, 5.5),
    }
}

/// Старение: клубы растут, плывут и плавно гаснут в общих буферах
/// анизотропных гауссовых сплатов; источники дыма выпускают клубы;
/// отжившее убирается.
fn age(
    mut commands: Commands,
    art: Res<DustArt>,
    mut meshes: ResMut<Assets<Mesh>>,
    cameras: Query<&Transform, (With<Camera3d>, Without<Puff>)>,
    mut puffs: Query<(Entity, &mut Puff, &mut Transform)>,
    mut layers: Query<(&DustLayer, &mut Visibility)>,
    mut smokers: Query<(Entity, &mut Smoker)>,
) {
    let d = look::dust();
    let camera_pos = cameras
        .iter()
        .next()
        .map_or(Vec3::new(0.0, 120.0, 180.0), |t| t.translation);

    let mut blend_items: Vec<(Vec3, Vec3, f32, f32, f32, [f32; 4])> = Vec::new();
    let mut add_buf = MeshBuf::default();

    for (e, mut p, mut tr) in puffs.iter_mut() {
        if p.age >= p.life {
            commands.entity(e).despawn();
            continue;
        }
        let t = p.age as f32 / p.life as f32;
        // Рост по корню: клуб раздувается сразу и потом только плывёт.
        let k = t.sqrt();
        let radius = (p.size0 + (p.size1 - p.size0) * k).max(0.01);
        let vel_now = p.vel;
        tr.translation += vel_now;

        let (stretch_scale, max_aspect) = puff_stretch(p.kind);
        let basis = splat::project_anisotropic_basis(
            tr.translation,
            vel_now,
            camera_pos,
            radius,
            stretch_scale,
            max_aspect,
        );
        tr.scale = Vec3::new(basis.semi_major, basis.semi_minor, radius);
        tr.rotation = Quat::from_mat3(&Mat3::from_cols(basis.major, basis.minor, basis.view));

        match p.kind {
            PuffKind::Dust => {
                p.vel *= d.dust_drag;
                p.vel.y -= d.dust_settle * p.size1;
                let a = art.dust_alpha * (1.0 - t * t);
                blend_items.push((
                    tr.translation,
                    vel_now,
                    radius,
                    stretch_scale,
                    max_aspect,
                    [art.dust_linear[0], art.dust_linear[1], art.dust_linear[2], a],
                ));
            }
            PuffKind::Smoke => {
                p.vel *= d.smoke_drag;
                p.vel.y += d.smoke_lift * p.size1;
                let a = art.smoke_alpha * (1.0 - t * t);
                blend_items.push((
                    tr.translation,
                    vel_now,
                    radius,
                    stretch_scale,
                    max_aspect,
                    [art.smoke_linear[0], art.smoke_linear[1], art.smoke_linear[2], a],
                ));
            }
            PuffKind::Spark => {
                p.vel.y -= d.spark_g * p.size0.max(0.05);
                let fade = (1.0 - t) * (1.0 - t);
                splat::emit_anisotropic_splat(
                    &mut add_buf,
                    tr.translation,
                    vel_now,
                    camera_pos,
                    radius,
                    stretch_scale,
                    max_aspect,
                    [
                        look::SPARK_GLOW[0] * fade,
                        look::SPARK_GLOW[1] * fade,
                        look::SPARK_GLOW[2] * fade,
                        1.0,
                    ],
                );
            }
        }
        p.age += 1;
    }

    blend_items.sort_by(|a, b| {
        camera_pos
            .distance_squared(b.0)
            .total_cmp(&camera_pos.distance_squared(a.0))
    });
    let mut blend_buf = MeshBuf::default();
    for (pos, vel, radius, stretch_scale, max_aspect, color) in blend_items {
        splat::emit_anisotropic_splat(
            &mut blend_buf,
            pos,
            vel,
            camera_pos,
            radius,
            stretch_scale,
            max_aspect,
            color,
        );
    }

    let has_blend = !blend_buf.is_empty();
    let has_add = !add_buf.is_empty();
    if has_blend {
        if let Some(mut asset) = meshes.get_mut(&art.blend_mesh) {
            *asset = splat::splat_mesh(blend_buf);
        }
    }
    if has_add {
        if let Some(mut asset) = meshes.get_mut(&art.add_mesh) {
            *asset = splat::splat_mesh(add_buf);
        }
    }
    for (layer, mut vis) in &mut layers {
        let active = if layer.0 { has_add } else { has_blend };
        *vis = if active {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
    }

    for (e, mut s) in smokers.iter_mut() {
        if s.left == 0 {
            commands.entity(e).despawn();
            continue;
        }
        if s.wait > 0 {
            s.wait -= 1;
            continue;
        }
        let h = hash(s.at.x as i32, s.at.z as i32, s.left as i32, s.seed);
        let r = d.smoke_size.0;
        let at = s.at + Vec3::new(signed(h) * r, r * 0.5, signed(h >> 7) * r);
        // Ветра нет, но дым не стоит столбом: лёгкий снос в одну
        // сторону на всю жизнь источника.
        let drift = Vec3::new(signed(s.seed) * 0.5, 1.0, signed(s.seed >> 9) * 0.5).normalize();
        let vel = drift * d.smoke_speed * (0.7 + 0.6 * frac(h >> 13));
        puff(
            &mut commands,
            &art,
            PuffKind::Smoke,
            at,
            vel,
            d.smoke_size.0,
            d.smoke_size.1,
            d.smoke_frames,
        );
        s.left -= 1;
        s.wait = d.smoke_every;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dust_plugin_batches_four_vertex_velocity_stretched_splats_and_retires_cleanly() {
        let mut app = App::new();
        app.add_plugins(DustPlugin);
        app.world_mut()
            .spawn((Camera3d::default(), Transform::from_xyz(0.0, 50.0, 120.0)));
        app.update();

        app.world_mut().resource_scope(|world, art: Mut<DustArt>| {
            let mut commands = world.commands();
            Dust::burst(&mut commands, &art, Vec3::new(0.0, 4.0, 0.0), 8.0, (1, 2, 3));
            track_dust(
                &mut commands,
                &art,
                Vec3::new(10.0, 2.0, 0.0),
                Vec3::X,
                12.0,
                7,
            );
        });
        app.world_mut().flush();
        app.update();

        let d = look::dust();
        let expected_blend = d.blast_puffs + 1;
        let expected_sparks = d.blast_sparks;

        let art = app.world().resource::<DustArt>();
        let meshes = app.world().resource::<Assets<Mesh>>();
        let blend = meshes.get(&art.blend_mesh).expect("blend splat mesh");
        let add = meshes.get(&art.add_mesh).expect("additive spark splat mesh");
        assert_eq!(blend.count_vertices(), expected_blend * 4);
        assert_eq!(
            blend.indices().map(|i| i.len()),
            Some(expected_blend * 6)
        );
        assert_eq!(add.count_vertices(), expected_sparks * 4);
        assert_eq!(
            add.indices().map(|i| i.len()),
            Some(expected_sparks * 6)
        );

        let mut stretched = false;
        let mut q = app.world_mut().query::<(&Puff, &Transform)>();
        for (p, tr) in q.iter(app.world()) {
            if p.kind == PuffKind::Spark {
                stretched |= tr.scale.x > tr.scale.y;
            }
        }
        assert!(stretched, "ballistic spark splats were not stretched along velocity");

        for _ in 0..(d.dust_frames * 2 + 4) {
            app.update();
        }
        assert_eq!(
            app.world_mut().query::<&Puff>().iter(app.world()).count(),
            0
        );
        for (_, vis) in app.world_mut().query::<(&DustLayer, &Visibility)>().iter(app.world()) {
            assert_eq!(*vis, Visibility::Hidden);
        }
    }
}

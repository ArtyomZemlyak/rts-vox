//! Render-only forward PBR adapter (`ArmorExt v2`). Base material ownership stays in the atlas.
use super::polygon::qoi;
use bevy::{
    asset::{RenderAssetUsages, uuid_handle},
    pbr::{ExtendedMaterial, MaterialExtension},
    prelude::*,
    render::{render_resource::AsBindGroup, storage::ShaderBuffer},
    shader::{ShaderRef, ValidateShader},
};

const SHADER: Handle<Shader> = uuid_handle!("e84bc830-8407-4ee3-bc77-544ec93dae91");
pub const DEFAULT_DETAIL_SCALE: f32 = 0.45;
pub const SHIELD_IMPACT_IDLE: Vec4 = Vec4::new(0.0, 0.0, 0.0, -1.0);
/// Default linear biome weathering tint `(r, g, b, wetness)` (temperate dry field earth).
pub const DEFAULT_WEATHER: Vec4 = Vec4::new(0.34, 0.30, 0.22, 0.25);
/// Default full-charge electric-cyan holographic shield `(tint_rgb, charge_ratio)`.
pub const DEFAULT_SHIELD_COLOR_CHARGE: Vec4 = Vec4::new(0.26, 0.90, 1.0, 1.0);
/// Opaque-unit `impact` sentinel for turrets and elevated articulated child segments (`SegFrame`):
/// sets `hull_base_y = -64.0` (`w = -1.0` idle) so upper turrets, gun barrels, and raised limbs
/// never pick up false lower-hull ground mud (`P2-2`).
pub const NO_GROUND_MUD_IMPACT: Vec4 = Vec4::new(0.0, 0.0, -64.0, -1.0);
/// `MeshTag(1)` slot in `@binding(109)` shared storage buffer carrying [`NO_GROUND_MUD_IMPACT`].
pub const NO_GROUND_MUD_TAG: u32 = 1;
/// Base slot in `@binding(109)` for instanced multi-hit holographic shields (`5 Vec4` per shield:
/// `color_charge` + `4` independent decaying hit shockwaves `(local_dir.xyz, age)`).
/// Slot `0` serves `Surface::Energy` unit shields; slots `1..MAX_SHIELD_SLOTS` serve `FieldShieldDome(idx)`.
pub const SHIELD_TAG_BASE: u32 = 2;
pub const SHIELD_STRIDE: u32 = 5;
pub const SHIELD_MAX_HITS: usize = 4;
pub const MAX_SHIELD_SLOTS: usize = 128;
/// Base slot in `@binding(109)` for strided per-unit records (`6 Vec4` per unit:
/// `+0` kinematics, `+1` barrel thermal/muzzle, `+2..=+5` up to 4 local-space impact decals).
pub const UNIT_TAG_BASE: u32 = SHIELD_TAG_BASE + (MAX_SHIELD_SLOTS as u32) * SHIELD_STRIDE;
pub const UNIT_STRIDE: u32 = 6;
pub const UNIT_DECAL_SLOTS: usize = 4;
/// Legacy alias kept for tests/callers referring to the unit base offset in `@binding(109)`.
pub const VEHICLE_KINEMATICS_TAG_BASE: u32 = UNIT_TAG_BASE;
/// High-bit `MeshTag` flag suppressing lower-hull ground mud, track scroll, and engine vents
/// while preserving the unit's low-24-bit slot index for barrel heat & local-space decals.
pub const TAG_FLAG_ELEVATED: u32 = 1u32 << 31;
/// High-bit `MeshTag` flag marking turret/cannon meshes eligible for hot carbon barrel effects.
pub const TAG_FLAG_BARREL: u32 = 1u32 << 30;
/// High-bit `MeshTag` flag suppressing root-body local-space decals on non-root child segments
/// whose mesh origin is an attachment pivot rather than `root_centre` (and on recoiling cannons).
pub const TAG_FLAG_NO_DECALS: u32 = 1u32 << 29;
/// High-bit `MeshTag` flag marking root turret meshes (`w.2 == None && w.3 == true`) so local-space
/// impact decals partition strictly by hull vs turret ownership without cross-bleeding.
pub const TAG_FLAG_TURRET: u32 = 1u32 << 28;
/// High-bit `MeshTag` flag marking overflow `FieldShieldDome` instances (`idx >= MAX_SHIELD_SLOTS - 1`)
/// so they render cleanly as default full-charge hex domes without aliasing slot 127.
pub const TAG_FLAG_DOME: u32 = 1u32 << 27;
/// Overflow sentinel `MeshTag` for `FieldShieldDome(idx)` when `idx >= MAX_SHIELD_SLOTS - 1`.
pub const SHIELD_DOME_OVERFLOW_TAG: u32 = TAG_FLAG_DOME;
/// Bias added to `abs(dec.w)` for turret-owned decals (`abs(w) >= 32.0` -> turret, `< 32.0` -> hull).
pub const DECAL_TURRET_BIAS: f32 = 64.0;
/// Low-24-bit mask extracting the `@binding(109)` storage slot index from a `MeshTag`.
pub const TAG_SLOT_MASK: u32 = 0x00FF_FFFF;
/// Pre-sized default storage capacity (`8,192` Vec4 slots = `128 KiB`), covering `128` multi-hit
/// shields + `1,258` units out of the box and doubling cleanly for `5,000+` fleet stress tests
/// with zero new SSBO bindings.
pub const DEFAULT_KINEMATICS_CAPACITY: usize = 8192;
pub type ArmorMaterial = ExtendedMaterial<StandardMaterial, ArmorExt>;

/// Compute the `MeshTag` (`SHIELD_TAG_BASE + shield_slot * 5`) for shield slot `shield_slot`
/// (`0` = `Surface::Energy` unit shields, `1 + dome_idx` = `FieldShieldDome(dome_idx)`).
#[inline]
pub fn shield_slot_tag(shield_slot: usize) -> u32 {
    let clamped = shield_slot.min(MAX_SHIELD_SLOTS - 1) as u32;
    SHIELD_TAG_BASE + clamped * SHIELD_STRIDE
}

/// Compute the `MeshTag` for `FieldShieldDome(dome_index)` in the shared `@binding(109)` buffer.
/// Overflow domes (`dome_index >= MAX_SHIELD_SLOTS - 1`) map cleanly to [`SHIELD_DOME_OVERFLOW_TAG`]
/// instead of aliasing the last active dome slot.
#[inline]
pub fn field_shield_dome_tag(dome_index: usize) -> u32 {
    if dome_index >= MAX_SHIELD_SLOTS - 1 {
        SHIELD_DOME_OVERFLOW_TAG
    } else {
        shield_slot_tag(dome_index + 1)
    }
}

/// Compute the base `@binding(109)` slot index (`UNIT_TAG_BASE + unit_id * UNIT_STRIDE`) for `unit_id`.
#[inline]
pub fn unit_slot_base(unit_id: usize) -> Option<usize> {
    unit_id
        .checked_mul(UNIT_STRIDE as usize)?
        .checked_add(UNIT_TAG_BASE as usize)
}

/// Compute the grounded-hull `MeshTag` (`UNIT_TAG_BASE + unit_id * UNIT_STRIDE`) into `@binding(109)`.
#[inline]
pub fn vehicle_kinematics_tag(unit_id: usize) -> u32 {
    unit_slot_base(unit_id)
        .and_then(|s| u32::try_from(s).ok())
        .filter(|&s| s <= TAG_SLOT_MASK)
        .unwrap_or(TAG_SLOT_MASK)
}

/// Compute the `MeshTag` for a root turret whose gun barrel is part of the root turret mesh:
/// elevated (no ground mud), turret-owned decals only, and barrel-thermal enabled.
#[inline]
pub fn vehicle_turret_tag(unit_id: usize) -> u32 {
    vehicle_kinematics_tag(unit_id) | TAG_FLAG_ELEVATED | TAG_FLAG_TURRET | TAG_FLAG_BARREL
}

/// Compute the `MeshTag` for a root turret housing whose barrel lives on a separate mesh
/// (split Foundry cannons, `ArtilleryTurretT3` siege barrel, `Commander`/`Walker04` arm weapons):
/// elevated (no ground mud), turret-owned decals only, NO barrel-thermal on the housing.
#[inline]
pub fn vehicle_turret_housing_tag(unit_id: usize) -> u32 {
    vehicle_kinematics_tag(unit_id) | TAG_FLAG_ELEVATED | TAG_FLAG_TURRET
}

/// Compute the `MeshTag` for a recoiling split Foundry cannon barrel (`FOUNDRY_CANNON_0/1_SEG`):
/// elevated (no ground mud), barrel-thermal enabled, decals suppressed to prevent mantlet bleed.
#[inline]
pub fn vehicle_cannon_barrel_tag(unit_id: usize) -> u32 {
    vehicle_kinematics_tag(unit_id) | TAG_FLAG_ELEVATED | TAG_FLAG_BARREL | TAG_FLAG_NO_DECALS
}

/// Compute the `MeshTag` for an elevated root hull (e.g. `SkobaDrone`, walker torso):
/// no ground mud, no barrel soot, hull-owned root-local impact decals enabled.
#[inline]
pub fn vehicle_elevated_tag(unit_id: usize) -> u32 {
    vehicle_kinematics_tag(unit_id) | TAG_FLAG_ELEVATED
}

/// Compute the `MeshTag` for a ground-contact walker foot segment: grounded mud enabled,
/// root-local impact decals suppressed because the mesh origin is the ankle pivot.
#[inline]
pub fn vehicle_foot_tag(unit_id: usize) -> u32 {
    vehicle_kinematics_tag(unit_id) | TAG_FLAG_NO_DECALS
}

/// Compute the `MeshTag` for an articulated siege cannon barrel (`ArtilleryTurretT3` segment 0):
/// elevated (no ground mud), barrel-thermal enabled, root-local decals suppressed.
#[inline]
pub fn vehicle_siege_barrel_tag(unit_id: usize) -> u32 {
    vehicle_kinematics_tag(unit_id) | TAG_FLAG_ELEVATED | TAG_FLAG_BARREL | TAG_FLAG_NO_DECALS
}

/// Slot index of unit `unit_id`'s barrel thermal/muzzle `Vec4` (`+1` in unit stride).
#[inline]
pub fn vehicle_barrel_slot(unit_id: usize) -> Option<usize> {
    unit_slot_base(unit_id)?.checked_add(1)
}

/// Slot index of unit `unit_id`'s local-space impact decal `decal_idx` (`0..4`, `+2..=+5` in unit stride).
#[inline]
pub fn vehicle_decal_slot(unit_id: usize, decal_idx: usize) -> Option<usize> {
    if decal_idx >= UNIT_DECAL_SLOTS {
        return None;
    }
    unit_slot_base(unit_id)?.checked_add(2 + decal_idx)
}

/// Pack holographic shield `(tint_rgb, charge_ratio)` for slot `+0` of a shield stride.
#[inline]
pub fn shield_color_charge(charge_ratio: f32) -> Vec4 {
    let k = if charge_ratio.is_finite() {
        charge_ratio.clamp(0.0, 1.0)
    } else {
        0.0
    };
    Vec4::new(
        0.26 + 0.34 * (1.0 - k),
        0.82 + 0.08 * k,
        0.95 + 0.05 * k,
        k,
    )
}

/// Pack a single decaying shield hit shockwave `(local_dir.xyz, age)` for slots `+1..=+4`.
#[inline]
pub fn shield_hit_shockwave(local_dir: Vec3, age: f32) -> Vec4 {
    if !age.is_finite() || age < 0.0 {
        return SHIELD_IMPACT_IDLE;
    }
    let dir = local_dir.normalize_or(Vec3::X);
    Vec4::new(dir.x, dir.y, dir.z, age)
}

/// Pack `(barrel_heat, shots_carbon)` in `[0.0, 1.0]` into an exact IEEE-754 integer float
/// `carbon_u8 * 256.0 + heat_u8` (`0.0..=65535.0`, zero remainder operator needed in WGSL).
#[inline]
pub fn pack_barrel_heat_carbon(barrel_heat: f32, shots_carbon: f32) -> f32 {
    let heat = if barrel_heat.is_finite() {
        barrel_heat.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let carbon = if shots_carbon.is_finite() {
        shots_carbon.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let h_i = (heat * 255.0).round() as u32;
    let c_i = (carbon * 255.0).round() as u32;
    (c_i * 256 + h_i) as f32
}

/// Unpack `(barrel_heat, shots_carbon)` from [`pack_barrel_heat_carbon`].
#[inline]
pub fn unpack_barrel_heat_carbon(packed: f32) -> (f32, f32) {
    let v = packed.max(0.0);
    let c_i = (v * (1.0 / 256.0)).floor();
    let h_i = v - c_i * 256.0;
    (
        (h_i * (1.0 / 255.0)).clamp(0.0, 1.0),
        (c_i * (1.0 / 255.0)).clamp(0.0, 1.0),
    )
}

/// Pack symmetric lateral barrel `(z_abs, z_half)` in world decimetres (`0.25 dm` quantization)
/// into an exact IEEE-754 integer float `z_abs_q * 256.0 + z_half_q`.
#[inline]
pub fn pack_barrel_z_band(z_abs: f32, z_half: f32) -> f32 {
    let za = if z_abs.is_finite() {
        z_abs.abs().clamp(0.0, 63.75)
    } else {
        0.0
    };
    let zh = if z_half.is_finite() {
        z_half.clamp(1.5, 63.75)
    } else {
        3.0
    };
    let za_i = (za * 4.0).round() as u32;
    let zh_i = (zh * 4.0).round() as u32;
    (za_i * 256 + zh_i) as f32
}

/// Unpack `(z_abs, z_half)` in world decimetres from [`pack_barrel_z_band`].
#[inline]
pub fn unpack_barrel_z_band(packed: f32) -> (f32, f32) {
    let v = packed.max(0.0);
    let za_i = (v * (1.0 / 256.0)).floor();
    let zh_i = v - za_i * 256.0;
    (za_i * 0.25, (zh_i * 0.25).max(1.5))
}

/// Pack per-unit barrel thermal & local muzzle geometry
/// `(packed_heat_carbon, packed_z_band, muzzle_x, muzzle_y)`.
#[inline]
pub fn vehicle_barrel_state(
    barrel_heat: f32,
    shots_carbon: f32,
    muzzle_x: f32,
    muzzle_y: f32,
    z_abs: f32,
    z_half: f32,
) -> Vec4 {
    let hc = pack_barrel_heat_carbon(barrel_heat, shots_carbon);
    let zb = pack_barrel_z_band(z_abs, z_half);
    let mx = if muzzle_x.is_finite() { muzzle_x } else { 0.0 };
    let my = if muzzle_y.is_finite() { muzzle_y } else { 0.0 };
    Vec4::new(hc, zb, mx, my)
}

/// Pack a local-space penetration bore impact decal (`w > 0.0`, radius in world decimetres)
/// tagged with hull (`turret == false`) or turret (`turret == true`) ownership.
#[inline]
pub fn impact_decal_penetration_owned(local_pos: Vec3, radius: f32, turret: bool) -> Vec4 {
    if !radius.is_finite() || radius <= 0.0 {
        return Vec4::ZERO;
    }
    let r = radius.clamp(0.5, 16.0);
    let w = if turret { r + DECAL_TURRET_BIAS } else { r };
    Vec4::new(local_pos.x, local_pos.y, local_pos.z, w)
}

/// Pack a local-space glancing ricochet gouge decal (`w < 0.0`, `-radius` in world decimetres)
/// tagged with hull (`turret == false`) or turret (`turret == true`) ownership.
#[inline]
pub fn impact_decal_ricochet_owned(local_pos: Vec3, radius: f32, turret: bool) -> Vec4 {
    if !radius.is_finite() || radius <= 0.0 {
        return Vec4::ZERO;
    }
    let r = radius.clamp(0.5, 16.0);
    let w = if turret { -(r + DECAL_TURRET_BIAS) } else { -r };
    Vec4::new(local_pos.x, local_pos.y, local_pos.z, w)
}

/// Pack a hull-owned local-space penetration bore impact decal (`w > 0.0`).
#[inline]
pub fn impact_decal_penetration(local_pos: Vec3, radius: f32) -> Vec4 {
    impact_decal_penetration_owned(local_pos, radius, false)
}

/// Pack a hull-owned local-space glancing ricochet gouge decal (`w < 0.0`).
#[inline]
pub fn impact_decal_ricochet(local_pos: Vec3, radius: f32) -> Vec4 {
    impact_decal_ricochet_owned(local_pos, radius, false)
}

/// Returns `true` if a packed impact decal `w` belongs to the rotating turret mesh.
#[inline]
pub fn impact_decal_is_turret(w: f32) -> bool {
    w.abs() >= 32.0
}

/// Decode the positive world-decimetre radius from a packed impact decal `w`.
#[inline]
pub fn impact_decal_radius(w: f32) -> f32 {
    let a = w.abs();
    if a <= 0.001 {
        0.0
    } else if a >= 32.0 {
        (a - DECAL_TURRET_BIAS).max(0.0)
    } else {
        a
    }
}

/// Reset a unit's 6-slot region in-place to idle kinematics, zero barrel heat, and zero decals.
#[inline]
pub fn reset_unit_slots(slots: &mut [Vec4], unit_id: usize) {
    let Some(base) = unit_slot_base(unit_id) else {
        return;
    };
    if let Some(slice) = slots.get_mut(base..base + UNIT_STRIDE as usize) {
        slice[0] = SHIELD_IMPACT_IDLE;
        slice[1] = Vec4::ZERO;
        slice[2] = Vec4::ZERO;
        slice[3] = Vec4::ZERO;
        slice[4] = Vec4::ZERO;
        slice[5] = Vec4::ZERO;
    }
}

/// Initialize the default per-slot pattern for newly appended slots starting at `start_slot`.
pub fn init_kinematics_tail(slots: &mut [Vec4], start_slot: usize) {
    let unit_base = UNIT_TAG_BASE as usize;
    let stride = UNIT_STRIDE as usize;
    for (i, slot) in slots.iter_mut().enumerate().skip(start_slot) {
        if i == 0 {
            *slot = SHIELD_IMPACT_IDLE;
        } else if i == NO_GROUND_MUD_TAG as usize {
            *slot = NO_GROUND_MUD_IMPACT;
        } else if i < unit_base {
            let rel = i - SHIELD_TAG_BASE as usize;
            *slot = if rel.is_multiple_of(SHIELD_STRIDE as usize) {
                DEFAULT_SHIELD_COLOR_CHARGE
            } else {
                SHIELD_IMPACT_IDLE
            };
        } else {
            let rel = i - unit_base;
            *slot = if rel.is_multiple_of(stride) {
                SHIELD_IMPACT_IDLE
            } else {
                Vec4::ZERO
            };
        }
    }
}

/// Resize an existing `@binding(109)` slot mirror, initializing newly added unit records cleanly.
pub fn resize_kinematics_slots(slots: &mut Vec<Vec4>, new_len: usize) {
    if new_len <= slots.len() {
        return;
    }
    let old_len = slots.len();
    slots.resize(new_len, Vec4::ZERO);
    init_kinematics_tail(slots, old_len);
}

/// Build the initial `Vec<Vec4>` table for `@binding(109)` (`slot 0 = idle`,
/// `slot 1 = NO_GROUND_MUD_IMPACT`, `slots 2..642 = 128 multi-hit shields`,
/// `slots 642.. = strided per-unit kinematics + barrel thermal + 4 local-space decals`).
pub fn default_kinematics_slots(capacity: usize) -> Vec<Vec4> {
    let len = capacity.max(UNIT_TAG_BASE as usize + UNIT_STRIDE as usize);
    let mut slots = vec![Vec4::ZERO; len];
    init_kinematics_tail(&mut slots, 0);
    slots
}

/// Serialize `slots` into raw WGSL `array<vec4<f32>>` storage bytes (16 LE bytes per `Vec4`).
pub fn encode_kinematics_bytes(slots: &[Vec4]) -> Vec<u8> {
    let mut bytes = vec![0u8; slots.len() * 16];
    for (i, &v) in slots.iter().enumerate() {
        write_kinematics_slot(&mut bytes, i, v);
    }
    bytes
}

/// Allocate a shared GPU kinematics [`ShaderBuffer`] initialized to [`default_kinematics_slots`].
pub fn default_kinematics_buffer(capacity: usize) -> ShaderBuffer {
    let slots = default_kinematics_slots(capacity);
    ShaderBuffer::new(
        &encode_kinematics_bytes(&slots),
        RenderAssetUsages::default(),
    )
}

/// Overwrite a single 16-byte `vec4<f32>` slot inside `ShaderBuffer.data` in-place.
#[inline]
pub fn write_kinematics_slot(bytes: &mut [u8], slot: usize, value: Vec4) {
    let base = slot * 16;
    if let Some(dst) = bytes.get_mut(base..base + 16) {
        dst[0..4].copy_from_slice(&value.x.to_le_bytes());
        dst[4..8].copy_from_slice(&value.y.to_le_bytes());
        dst[8..12].copy_from_slice(&value.z.to_le_bytes());
        dst[12..16].copy_from_slice(&value.w.to_le_bytes());
    }
}

/// Read back a 16-byte `vec4<f32>` slot from `ShaderBuffer.data`.
#[inline]
pub fn read_kinematics_slot(bytes: &[u8], slot: usize) -> Option<Vec4> {
    let base = slot.checked_mul(16)?;
    let src = bytes.get(base..base + 16)?;
    Some(Vec4::new(
        f32::from_le_bytes(src[0..4].try_into().ok()?),
        f32::from_le_bytes(src[4..8].try_into().ok()?),
        f32::from_le_bytes(src[8..12].try_into().ok()?),
        f32::from_le_bytes(src[12..16].try_into().ok()?),
    ))
}

/// Pack opaque-unit living vehicle kinematics into the shared `@binding(108)` `impact`
/// uniform slot (`layered_mode < 1.5`, zero extra shader bindings).
///
/// - `x = track_distance`: accumulated track travel distance in world units (`10 units = 1 m`)
/// - `y = load_heat`: normalized engine load / exhaust crevice warmth `[0.0, 1.0]`
/// - `z = hull_base_y`: local chassis bottom `y` reference (`0.0` default)
/// - `w = 1.0`: kinematics-active flag (`< 0.0` idle leaves static units at zero scroll/heat
///   while preserving the vertical lower-hull mud/field-dust weathering gradient)
pub fn vehicle_kinematics(track_distance: f32, load_heat: f32, hull_base_y: f32) -> Vec4 {
    let dist = if track_distance.is_finite() {
        track_distance
    } else {
        0.0
    };
    let heat = if load_heat.is_finite() {
        load_heat.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let base_y = if hull_base_y.is_finite() {
        hull_base_y
    } else {
        0.0
    };
    Vec4::new(dist, heat, base_y, 1.0)
}

#[derive(Asset, AsBindGroup, Reflect, Debug, Clone)]
pub struct ArmorExt {
    #[texture(100)]
    #[sampler(101)]
    pub grain: Handle<Image>,
    /// `x = cavity_enabled`, `y = layered_mode` (`0.0` = VXM2 legacy, `1.0` = VXM1 Faction PBR Array,
    /// `2.0` = Holographic `Surface::Energy` shield), `z = burned_mode` (`0.0` = live, `1.0` = charred wreck),
    /// `w = detail_scale` (default `0.45` tiles/m) or simulation-time seconds when `layered_mode == 2.0`.
    #[uniform(102)]
    pub params: Vec4,
    #[texture(103, dimension = "2d_array")]
    pub faction_albedo: Handle<Image>,
    #[texture(104, dimension = "2d_array")]
    pub faction_normal: Handle<Image>,
    #[texture(105, dimension = "2d_array")]
    pub faction_orm: Handle<Image>,
    #[texture(106)]
    #[sampler(107)]
    pub faction_grime: Handle<Image>,
    /// Dual-purpose uniform fallback slot:
    /// - When `layered_mode >= 1.5` (`Surface::Energy` shield): `xyz` = world position of the
    ///   freshest blast/hit, `w` = simulation-time age in seconds (`< 0.0` idle, `[0.0, 0.75]` active).
    /// - When `layered_mode < 1.5` (opaque units) and `MeshTag == 0`: fallback kinematics/mud reference.
    #[uniform(108)]
    pub impact: Vec4,
    /// Shared per-instance storage buffer indexed by Bevy 0.19 `MeshTag` (strictly 1 fragment
    /// SSBO total across opaque units AND holographic shields — 0 new SSBOs!):
    /// - `slot 0`: untagged fallback
    /// - `slot 1`: `NO_GROUND_MUD_IMPACT`
    /// - `slots 2..642`: `128` multi-hit holographic shields (`5 Vec4` each: `color_charge` + 4 hits)
    /// - `slots 642..`: strided per-unit records (`6 Vec4` each: kinematics + barrel + 4 decals)
    #[storage(109, read_only)]
    pub kinematics: Handle<ShaderBuffer>,
    /// Biome/mood/moisture-driven weathering parameters (`xyz` = linear dry weathering tint
    /// replacing hardcoded olive mud, `w` = surface wetness/moisture `[0.0, 1.0]`).
    #[uniform(110)]
    pub weather: Vec4,
}

impl MaterialExtension for ArmorExt {
    fn fragment_shader() -> ShaderRef {
        SHADER.into()
    }
}

pub struct ArmorPlugin;
impl Plugin for ArmorPlugin {
    fn build(&self, app: &mut App) {
        let source = crate::gas::world_shader_source(
            "model/armor_ext.wgsl",
            include_str!("armor_ext.wgsl"),
        );
        let mut shader = Shader::from_wgsl(source, "embedded/armor_ext.wgsl");
        shader.validate_shader = ValidateShader::Enabled;
        app.world_mut()
            .resource_mut::<Assets<Shader>>()
            .insert(SHADER.id(), shader)
            .unwrap();
        app.init_asset::<ShaderBuffer>();
        app.add_plugins(MaterialPlugin::<ArmorMaterial>::default());
    }
}

// Integer periodic filters match scripts/aaa_micro.py, including flooring
// negative gradients. Elongated machining marks ride on a softer paint field.
fn grain() -> Vec<u8> {
    let noise: Vec<i32> = (0..512 * 512u32)
        .map(|i| {
            let h = (i + 617).wrapping_mul(0x9e3779b9);
            let h = (h ^ (h >> 16)).wrapping_mul(0x7feb352d);
            ((h ^ (h >> 15)) >> 24) as i32 - 128
        })
        .collect();
    let at = |x: i32, y: i32| ((y & 511) * 512 + (x & 511)) as usize;
    let mut field = vec![0; noise.len()];
    let mut data = vec![0; noise.len() * 4];
    let code = |v: i32| (v + 128).clamp(0, 255) as u8;
    for y in 0..512 {
        for x in 0..512 {
            let i = at(x, y);
            let brush: i32 = (-8..=8).map(|k| noise[at(x + k, y)]).sum();
            let peel: i32 = (-1..=1)
                .map(|j| (-1..=1).map(|k| noise[at(x + k, y + j)]).sum::<i32>())
                .sum();
            field[i] = 2 * brush + 3 * peel + 6 * noise[i];
            data[i * 4 + 2] = code((brush + peel + 5 * noise[i]).div_euclid(10));
            data[i * 4 + 3] = code(field[i].div_euclid(24));
        }
    }
    for y in 0..512 {
        for x in 0..512 {
            let i = at(x, y) * 4;
            data[i] = code((field[at(x - 1, y)] - field[at(x + 1, y)]).div_euclid(176));
            data[i + 1] = code((field[at(x, y - 1)] - field[at(x, y + 1)]).div_euclid(176));
        }
    }
    data
}

pub fn detail_image() -> Image {
    let tile = qoi::build_tile(
        qoi::QoiImage {
            width: 512,
            height: 512,
            rgba: grain(),
        },
        qoi::MipMode::LinearData,
    );
    crate::tex::tile_image(tile, false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::vpak::FactionPbrSet;
    use bevy::{
        camera::RenderTarget,
        material::descriptor::PipelineDescriptor,
        render::{
            RenderApp, RenderPlugin,
            pipelined_rendering::PipelinedRenderingPlugin,
            render_resource::{CachedPipelineState, PipelineCache, TextureFormat},
            settings::{Backends, WgpuSettings},
        },
        window::ExitCondition,
        winit::WinitPlugin,
    };

    #[test]
    fn armor_ext_cold_deposit_is_burned_vxm2_only_and_preserves_sides() {
        let shader = include_str!("armor_ext.wgsl");
        let (_, vxm2) = shader.split_once("if params.y < 0.5 {").unwrap();
        let (before, guarded) = vxm2.split_once("if burned > 0.5 && ln.y > 0.32 {").unwrap();
        assert!(before.contains("let burned = select(0.0, 1.0, params.z >= 0.5);"));
        let (layer, _) = guarded.split_once("// Distance roughness floor").unwrap();
        assert_eq!(shader.matches("let residue = mix(carbon, oxide, ash);").count(), 1);
        assert!(layer.contains("let residue = mix(carbon, oxide, ash);"));
        assert!(layer.contains("smoothstep(0.32, 0.88, ln.y)"));
        assert!(layer.contains("smoothstep(0.001, 0.012, value)"));
        assert!(layer.contains("mix(paint, residue, 0.84 * cover)"));
        assert!(layer.contains("p.material.base_color.a"));
        assert_eq!(layer.matches("textureSampleGrad(").count(), 1);
        // An allegiance or unpowered transition cannot activate this layer.
        // Its only input state is the existing Burned material bit.
        for forbidden in ["get_tag(", "params.", "discard", "p.N =", "emissive", "p.V"] {
            assert!(!layer.contains(forbidden), "{forbidden}");
        }
    }

    #[test]
    fn armor_ext_cold_deposit_excludes_the_authoritative_fracture_lip() {
        let shader = include_str!("armor_ext.wgsl");
        assert!(shader.contains("(0.88 * in.color.r - in.color.b) / 0.0544"));
        assert!(shader.contains("cover *= 1.0 - smoothstep(0.0, 0.55, rim_weight)"));
        // Reuse the production cut operation. Its interpolated weights
        // have to survive even a strong variation in underlying plate wear.
        let vertex = |s: f32, weight: f32| {
            let mut rgba = [s, s * 0.94, s * 0.88, 1.0];
            crate::model::pbr_cut::scorch(&mut rgba, weight);
            Vec4::from_array(rgba)
        };
        let recover = |v: Vec4| ((0.88 * v.x - v.z) / 0.0544).clamp(0., 1.);
        for soot in [0.42, 0.60, 0.90] {
            for weight in [0., 0.18, 0.55, 0.74, 1.] {
                let v = vertex(soot, weight);
                assert!((recover(v) - weight).abs() < 0.00001);
                let mid = v.lerp(vertex(0.76, 1.), 0.5);
                assert!((recover(mid) - (weight + 1.) * 0.5).abs() < 0.00001);
            }
        }
    }

    #[test]
    fn armor_cavity_reuses_visibility_before_lighting() {
        let shader = include_str!("armor_ext.wgsl");
        let branch = shader
            .split_once("#ifndef SCREEN_SPACE_AMBIENT_OCCLUSION")
            .unwrap()
            .1;
        let (correction, lighting) = branch.split_once("#endif").unwrap();
        assert!(correction.contains("p.diffuse_occlusion.r"));
        assert!( correction.contains("min(p.specular_occlusion, visibility)") || shader.contains("min(p.specular_occlusion, visibility)") );
        assert!(!correction.contains("textureSample"));
        assert!(lighting.contains("apply_pbr_lighting(p)"));
        assert!(
            lighting.contains("(1.0 - p.material.metallic)"),
            "WorldSky hemisphere diffuse bounce must weight albedo by (1.0 - p.material.metallic)"
        );
        // Every texture read in ArmorExt v2 uses explicit gradients (`textureSampleGrad`),
        // with zero bare implicit-derivative `textureSample(` calls, and both VXM1 and
        // VXM2 branches sample `sample_grime_triplanar` for world-space weathering breakup.
        assert_eq!(shader.matches("textureSample(").count(), 0);
        assert!(shader.matches("textureSampleGrad(").count() >= 15);
        let (_, vxm2_branch) = shader.split_once("if params.y < 0.5").unwrap();
        assert!(vxm2_branch.contains("sample_grime_triplanar("));
        assert!(vxm2_branch.contains("lp * 0.014"));
        assert!(vxm2_branch.contains("smoothstep(0.45, 0.92, abs_n.y)"));
        assert!(shader.contains("wear_fade"));
        assert!(shader.contains("spec_aa_var"));
        // Holographic Surface::Energy Fresnel + sim-time scanline + impact ripple branch (params.y >= 1.5).
        assert!(shader.contains("params.y >= 1.5"));
        assert!(shader.contains("pow(max(1.0 - ndotv, 0.0), 2.35)"));
        assert!(shader.contains("mix(0.84, 1.26, sweep)"));
        assert!(shader.contains("@binding(108) var<uniform> impact: vec4<f32>;"));
        assert!(shader.contains("exp(-band * band)"));
        // VXM1 triplanar normal perturbation stays anchored in object-local axes and rotates
        // into world space via `local_normal_to_world` before projecting onto `p.N`.
        assert!(shader.contains("layer, ln, tw,"));
        assert!(shader.contains("9, ln, tw,"));
        assert!(shader.contains("let local_normal_to_world = transpose(mat3x3<f32>("));
        assert!(shader.contains("let tan_delta = world_delta - p.N * dot(p.N, world_delta);"));
    }

    #[test]
    fn armor_ext_living_vehicle_weathering_uses_shared_kinematics_storage_and_meshtag() {
        let shader = include_str!("armor_ext.wgsl");
        // 11 bindings total (`100..=108, 110` textures/uniforms + strictly ONE read-only storage
        // buffer at `@binding(109)` — ZERO new SSBO bindings!).
        assert_eq!(shader.matches("@binding(").count(), 11);
        assert_eq!(shader.matches("var<storage").count(), 1);
        assert!(shader.contains("@binding(109) var<storage, read> kinematics: array<vec4<f32>>;"));
        assert!(shader.contains("@binding(110) var<uniform> weather: vec4<f32>;"));
        assert!(!shader.contains("@binding(111)"));
        assert!(shader.contains("get_tag(instance_index)"));
        assert!(shader.contains("fn resolve_opaque_impact("));
        assert!(!shader.contains('%'));
        assert!(!shader.contains("normalize("));

        // Wave A3 invariants: DepthPrepass-guarded shield intersection seam with reverse-Z sky
        // guard, spherical hex lattice, 4-hit shield shockwave loop, 4-decal local-space loop,
        // biome-driven weathering, barrel soot/heat, and parallax iridescent armored optics.
        assert!(shader.contains("#ifdef DEPTH_PREPASS"));
        assert!(shader.contains("prepass_utils::prepass_depth("));
        assert!(shader.contains("depth_ndc_to_view_z("));
        assert!(shader.contains("scene_ndc > 1e-6"));
        assert!(shader.contains("fn sample_spherical_hex("));
        assert!(shader.contains("round((uv - gv) * 2.0)"));
        assert!(shader.contains("fn duff_orthonormal_basis("));
        assert!(!shader.contains("abs(ln.y) > 0.85"));
        assert!(shader.contains("1.0 - smoothstep(0.4, 1.5, px_world)"));
        assert!(shader.contains("if is_dome {"));
        assert!(shader.contains("decal_is_turret != is_turret_mesh"));
        assert!(shader.contains("let z_band = 1.0 - smoothstep("));
        assert!(shader.contains("fn evaluate_impact_decals("));
        assert!(shader.contains("fn compute_barrel_thermal("));
        assert!(shader.contains("fn apply_armored_optics("));
        assert!(!shader.contains("vec3<f32>(0.34, 0.30, 0.22)"));

        // Lower-hull mud/field-dust gradient, track scroll, vent warmth, impact decals, and
        // barrel thermal helpers exist and are wired in both VXM1 and VXM2 branches.
        assert!(shader.contains("fn compute_lower_hull_mud("));
        assert!(shader.contains("fn compute_track_scroll("));
        assert!(shader.contains("fn compute_vent_warmth("));
        let (before_vxm2, vxm2_branch) = shader.split_once("if params.y < 0.5").unwrap();
        let (_, vxm1_branch) = before_vxm2.split_once("} else if params.y >= 0.5 {").unwrap();
        for (name, branch) in [("VXM1", vxm1_branch), ("VXM2", vxm2_branch)] {
            assert!(
                branch.contains("resolve_opaque_impact(in.instance_index)"),
                "{name} missing MeshTag kinematics lookup"
            );
            assert!(
                branch.contains("compute_lower_hull_mud("),
                "{name} missing lower-hull mud gradient"
            );
            assert!(
                branch.contains("compute_track_scroll("),
                "{name} missing track belt scroll"
            );
            assert!(
                branch.contains("compute_vent_warmth("),
                "{name} missing engine-vent warmth"
            );
            assert!(
                branch.contains("evaluate_impact_decals("),
                "{name} missing local-space impact decals"
            );
            assert!(
                branch.contains("compute_barrel_thermal("),
                "{name} missing hot carbon barrel helper"
            );
            assert!(
                branch.contains("apply_armored_optics("),
                "{name} missing parallax armored optics helper"
            );
            assert!(
                branch.contains(".w >= 0.0"),
                "{name} missing idle w guard"
            );
        }

        // `vehicle_kinematics`, shield, barrel, and decal slot codecs pack/read cleanly.
        assert!(SHIELD_IMPACT_IDLE.w < 0.0);
        let kin = vehicle_kinematics(42.5, 1.4, -0.5);
        assert_eq!(kin, Vec4::new(42.5, 1.0, -0.5, 1.0));
        let sanitized = vehicle_kinematics(f32::NAN, f32::NEG_INFINITY, f32::INFINITY);
        assert_eq!(sanitized, Vec4::new(0.0, 0.0, 0.0, 1.0));
        assert_eq!(shield_slot_tag(0), SHIELD_TAG_BASE);
        assert_eq!(field_shield_dome_tag(0), SHIELD_TAG_BASE + SHIELD_STRIDE);
        assert_eq!(field_shield_dome_tag(3), SHIELD_TAG_BASE + 4 * SHIELD_STRIDE);
        assert_eq!(
            field_shield_dome_tag(MAX_SHIELD_SLOTS - 2),
            SHIELD_TAG_BASE + (MAX_SHIELD_SLOTS as u32 - 1) * SHIELD_STRIDE
        );
        assert_eq!(
            field_shield_dome_tag(MAX_SHIELD_SLOTS - 1),
            SHIELD_DOME_OVERFLOW_TAG,
            "overflow domes (>= 127) must map to SHIELD_DOME_OVERFLOW_TAG, never alias slot 127"
        );
        assert_ne!(
            field_shield_dome_tag(MAX_SHIELD_SLOTS - 2),
            field_shield_dome_tag(MAX_SHIELD_SLOTS - 1)
        );
        assert_eq!(vehicle_kinematics_tag(0), UNIT_TAG_BASE);
        assert_eq!(vehicle_kinematics_tag(1), UNIT_TAG_BASE + UNIT_STRIDE);
        assert_eq!(vehicle_turret_tag(0) & TAG_SLOT_MASK, UNIT_TAG_BASE);
        assert_ne!(vehicle_turret_tag(0) & TAG_FLAG_ELEVATED, 0);
        assert_ne!(vehicle_turret_tag(0) & TAG_FLAG_TURRET, 0);
        assert_ne!(vehicle_turret_tag(0) & TAG_FLAG_BARREL, 0);
        assert_ne!(vehicle_turret_housing_tag(0) & TAG_FLAG_ELEVATED, 0);
        assert_ne!(vehicle_turret_housing_tag(0) & TAG_FLAG_TURRET, 0);
        assert_eq!(vehicle_turret_housing_tag(0) & TAG_FLAG_BARREL, 0);
        assert_ne!(vehicle_cannon_barrel_tag(0) & TAG_FLAG_ELEVATED, 0);
        assert_ne!(vehicle_cannon_barrel_tag(0) & TAG_FLAG_BARREL, 0);
        assert_ne!(vehicle_cannon_barrel_tag(0) & TAG_FLAG_NO_DECALS, 0);
        assert_eq!(vehicle_elevated_tag(0) & TAG_FLAG_BARREL, 0);
        assert_eq!(vehicle_elevated_tag(0) & TAG_FLAG_TURRET, 0);
        assert_ne!(vehicle_foot_tag(0) & TAG_FLAG_NO_DECALS, 0);
        assert_eq!(
            impact_decal_penetration(Vec3::new(1.0, 2.0, 3.0), 3.2),
            Vec4::new(1.0, 2.0, 3.0, 3.2)
        );
        assert_eq!(
            impact_decal_ricochet(Vec3::new(-1.0, 4.0, 2.0), 2.8),
            Vec4::new(-1.0, 4.0, 2.0, -2.8)
        );
        let t_pen = impact_decal_penetration_owned(Vec3::new(2.0, 12.0, 0.5), 3.6, true);
        assert!(t_pen.w > 0.0 && impact_decal_is_turret(t_pen.w));
        assert!((impact_decal_radius(t_pen.w) - 3.6).abs() < 1e-5);
        let t_ric = impact_decal_ricochet_owned(Vec3::new(-2.0, 14.0, -0.5), 2.4, true);
        assert!(t_ric.w < 0.0 && impact_decal_is_turret(t_ric.w));
        assert!((impact_decal_radius(t_ric.w) - 2.4).abs() < 1e-5);
        assert!(!impact_decal_is_turret(3.2));
        assert!(!impact_decal_is_turret(-2.8));

        let packed_b = vehicle_barrel_state(1.5, -0.2, 24.0, 14.0, 5.0, 3.0);
        assert_eq!(unpack_barrel_heat_carbon(packed_b.x), (1.0, 0.0));
        assert_eq!(unpack_barrel_z_band(packed_b.y), (5.0, 3.0));
        assert_eq!((packed_b.z, packed_b.w), (24.0, 14.0));
        let packed_b2 = vehicle_barrel_state(0.72, 0.58, 18.0, 22.0, 13.0, 5.0);
        let (h2, c2) = unpack_barrel_heat_carbon(packed_b2.x);
        assert!((h2 - 0.72).abs() < 0.005 && (c2 - 0.58).abs() < 0.005);
        assert_eq!(unpack_barrel_z_band(packed_b2.y), (13.0, 5.0));
        assert_eq!(pack_barrel_heat_carbon(0.0, 0.0), 0.0);
        assert_eq!(unpack_barrel_heat_carbon(pack_barrel_heat_carbon(1.0, 1.0)), (1.0, 1.0));

        let mut buf = default_kinematics_buffer(8);
        let bytes = buf.data.as_mut().expect("kinematics buffer bytes");
        assert_eq!(read_kinematics_slot(bytes, 0), Some(SHIELD_IMPACT_IDLE));
        assert_eq!(
            read_kinematics_slot(bytes, NO_GROUND_MUD_TAG as usize),
            Some(NO_GROUND_MUD_IMPACT)
        );
        assert_eq!(
            read_kinematics_slot(bytes, field_shield_dome_tag(0) as usize),
            Some(DEFAULT_SHIELD_COLOR_CHARGE)
        );
        assert_eq!(
            read_kinematics_slot(bytes, field_shield_dome_tag(0) as usize + 1),
            Some(SHIELD_IMPACT_IDLE)
        );
        let tag0 = vehicle_kinematics_tag(0) as usize;
        assert_eq!(read_kinematics_slot(bytes, tag0), Some(SHIELD_IMPACT_IDLE));
        assert_eq!(read_kinematics_slot(bytes, vehicle_barrel_slot(0).unwrap()), Some(Vec4::ZERO));
        assert_eq!(read_kinematics_slot(bytes, vehicle_decal_slot(0, 0).unwrap()), Some(Vec4::ZERO));
        write_kinematics_slot(bytes, tag0, kin);
        assert_eq!(read_kinematics_slot(bytes, tag0), Some(kin));
    }

    #[test]
    fn armor_ext_no_ground_mud_impact_gates_turrets_and_elevated_segments_unconditionally() {
        let shader = include_str!("armor_ext.wgsl");
        // Both VXM1 and VXM2 branches read `kin_impact.z` directly as `hull_base_y` so
        // `NO_GROUND_MUD_TAG` (`z = -64.0`, `w = -1.0`) suppresses lower-hull mud
        // without activating track scroll or engine-vent heat.
        assert_eq!(SHIELD_IMPACT_IDLE, Vec4::new(0.0, 0.0, 0.0, -1.0));
        assert_eq!(NO_GROUND_MUD_IMPACT, Vec4::new(0.0, 0.0, -64.0, -1.0));
        assert!(NO_GROUND_MUD_IMPACT.w < 0.0);
        assert!(NO_GROUND_MUD_IMPACT.z <= -64.0);
        assert!(!shader.contains("select(0.0, impact.z, kin_active"));
        assert!(!shader.contains("select(0.0, kin_impact.z, kin_active"));

        let (before_vxm2, vxm2_branch) = shader.split_once("if params.y < 0.5").unwrap();
        let (_, vxm1_branch) = before_vxm2.split_once("} else if params.y >= 0.5 {").unwrap();
        assert!(
            vxm1_branch.contains("let hull_base_y = kin_impact.z;"),
            "VXM1 must read hull_base_y unconditionally from kin_impact.z"
        );
        assert!(
            vxm2_branch.contains("let hull_base_y2 = kin_impact2.z;"),
            "VXM2 must read hull_base_y2 unconditionally from kin_impact2.z"
        );
    }

    #[test]
    fn armor_ext_grain_matches_showcase() {
        let data = grain();
        assert_eq!(data.len(), 512 * 512 * 4);
        let checksum: u64 = data
            .into_iter()
            .zip(1_u64..)
            .map(|(x, i)| u64::from(x) * i)
            .sum();
        assert_eq!(checksum, 69_681_985_046_819);
    }

    #[test]
    fn armor_plugin_orders_prepare_erased_assets_after_gpu_shader_buffer() {
        use bevy::{
            app::SubApp,
            ecs::schedule::{IntoSystemSet, NodeId},
            render::{
                Render, RenderApp,
                erased_render_asset::prepare_erased_assets,
                render_asset::{RenderAssetBytesPerFrameLimiter, RenderAssetPlugin, prepare_assets},
                storage::GpuShaderBuffer,
            },
        };

        let mut app = App::new();
        app.add_plugins(AssetPlugin::default())
            .init_asset::<Shader>();
        let mut render_app = SubApp::new();
        render_app.init_resource::<RenderAssetBytesPerFrameLimiter>();
        render_app.init_schedule(Render);
        app.insert_sub_app(RenderApp, render_app);
        app.add_plugins((
            RenderAssetPlugin::<GpuShaderBuffer>::default(),
            ArmorPlugin,
        ));
        app.finish();
        app.cleanup();

        let render_sub = app.sub_app_mut(RenderApp);
        render_sub.world_mut().schedule_scope(Render, |_world, schedule| {
            let sets = &schedule.graph().system_sets;
            let buf_set = sets
                .get_key(prepare_assets::<GpuShaderBuffer>.into_system_set().intern())
                .expect("prepare_assets::<GpuShaderBuffer> set");
            let armor_set = sets
                .get_key(
                    prepare_erased_assets::<MeshMaterial3d<ArmorMaterial>>
                        .into_system_set()
                        .intern(),
                )
                .expect("prepare_erased_assets::<MeshMaterial3d<ArmorMaterial>> set");
            let hier = schedule.graph().hierarchy().graph();
            let armor_systems: Vec<_> = schedule
                .graph()
                .systems
                .iter()
                .filter_map(|(k, _, _)| {
                    hier.contains_edge(NodeId::Set(armor_set), NodeId::System(k))
                        .then_some(k)
                })
                .collect();
            assert_eq!(
                armor_systems.len(),
                1,
                "prepare_erased_assets::<MeshMaterial3d<ArmorMaterial>> must be registered once"
            );
            let dep = schedule.graph().dependency().graph();
            assert!(
                dep.contains_edge(NodeId::Set(buf_set), NodeId::System(armor_systems[0]))
                    || dep.contains_edge(NodeId::Set(buf_set), NodeId::Set(armor_set)),
                "ArmorMaterial prepare_erased_assets must be ordered strictly after prepare_assets::<GpuShaderBuffer>"
            );
        });
    }

    #[test]
    fn armor_ext_shader_cache_naga_vulkan() {
        validate_armor_pipeline(false);
    }

    #[test]
    #[ignore = "requires a Vulkan adapter with experimental ray queries and the extended view layout"]
    fn armor_incident_field_compiles_both_cameras_without_affecting_blend_on_vulkan() {
        validate_armor_pipeline(true);
    }

    fn validate_armor_pipeline(incident: bool) {
        // Use the real forward mesh specialization, bind group layouts, shader
        // defs and imports. PipelineCache invokes ShaderCache and Naga validation
        // for BOTH opaque (layered_mode=0.0 VXM2, 1.0 VXM1) and AlphaMode::Blend
        // (layered_mode=2.0 Holographic Surface::Energy) ArmorExt pipelines, and
        // exercises live `Last`-schedule ArmorExt<->StandardMaterial Transparent3d
        // swaps alongside translucent StandardMaterial meshes via patched `bevy_pbr`.
        assert!(include_str!("../../Cargo.toml").contains("bevy = { version = \"=0.19.1\""));
        assert!(!include_str!("armor_ext.wgsl").contains('%'));
        assert!(!include_str!("armor_ext.wgsl").contains("normalize("));

        #[derive(Component)]
        struct SwapProbe;

        #[derive(Resource, Default)]
        struct SwapState {
            step: u32,
            armor_blend: Handle<ArmorMaterial>,
            std_blend: Handle<StandardMaterial>,
            std_opaque: Handle<StandardMaterial>,
        }

        fn swap_in_last(
            mut commands: Commands,
            mut state: ResMut<SwapState>,
            probes: Query<Entity, With<SwapProbe>>,
        ) {
            state.step += 1;
            let Ok(entity) = probes.single() else {
                return;
            };
            match state.step {
                6 => {
                    commands
                        .entity(entity)
                        .remove::<MeshMaterial3d<ArmorMaterial>>()
                        .insert(MeshMaterial3d(state.std_opaque.clone()));
                }
                8 => {
                    commands
                        .entity(entity)
                        .remove::<MeshMaterial3d<StandardMaterial>>()
                        .insert(MeshMaterial3d(state.armor_blend.clone()));
                }
                10 => {
                    commands
                        .entity(entity)
                        .remove::<MeshMaterial3d<ArmorMaterial>>()
                        .insert(MeshMaterial3d(state.std_blend.clone()));
                }
                12 => {
                    commands
                        .entity(entity)
                        .remove::<MeshMaterial3d<StandardMaterial>>()
                        .insert(MeshMaterial3d(state.armor_blend.clone()));
                }
                _ => {}
            }
        }

        let mut app = App::new();
        app.add_plugins(
            DefaultPlugins
                .set(WindowPlugin {
                    primary_window: None,
                    exit_condition: ExitCondition::DontExit,
                    ..default()
                })
                .set(RenderPlugin {
                    render_creation: WgpuSettings {
                        backends: Some(Backends::VULKAN),
                        ..default()
                    }
                    .into(),
                    synchronous_pipeline_compilation: true,
                    ..default()
                })
                .disable::<WinitPlugin>()
                .disable::<PipelinedRenderingPlugin>()
                .disable::<bevy::log::LogPlugin>(),
        )
        .add_plugins(ArmorPlugin)
        .init_resource::<SwapState>()
        .add_systems(Last, swap_in_last);
        if incident {
            // Exercise the new layout without giving these views a producer.
            // Every one must be able to bind and safely skip the fallback.
            app.sub_app_mut(RenderApp)
                .insert_resource(bevy::pbr::EnableSurfaceLighting);
        }
        while app.plugins_state() == bevy::app::PluginsState::Adding {
            bevy::tasks::tick_global_task_pools_on_main_thread();
        }
        app.finish();
        app.cleanup();
        let world = app.world_mut();
        let mut images = world.resource_mut::<Assets<Image>>();
        let target_plain = images.add(Image::new_target_texture(
            32,
            32,
            TextureFormat::Rgba8UnormSrgb,
            None,
        ));
        let target_persp_prepass = images.add(Image::new_target_texture(
            32,
            32,
            TextureFormat::Rgba8UnormSrgb,
            None,
        ));
        let probe = incident.then(|| {
            use bevy::render::render_resource::{
                Extent3d, TextureDimension, TextureViewDescriptor, TextureViewDimension,
            };
            let mut image = Image::new_fill(
                Extent3d { width: 4, height: 4, depth_or_array_layers: 6 },
                TextureDimension::D2,
                &[0; 8],
                TextureFormat::Rgba16Float,
                bevy::asset::RenderAssetUsages::all(),
            );
            image.texture_view_descriptor = Some(TextureViewDescriptor {
                dimension: Some(TextureViewDimension::Cube),
                ..default()
            });
            images.add(image)
        });
        let target_ortho_prepass = images.add(Image::new_target_texture(
            32,
            32,
            TextureFormat::Rgba8UnormSrgb,
            None,
        ));
        let grain = images.add(detail_image());
        let fb = FactionPbrSet::fallback();
        let faction_albedo = images.add(fb.albedo);
        let faction_normal = images.add(fb.normal);
        let faction_orm = images.add(fb.orm);
        let faction_grime = images.add(fb.grime);
        let mut cube = Mesh::from(Cuboid::default());
        cube.generate_tangents().unwrap();
        let mesh = world.resource_mut::<Assets<Mesh>>().add(cube);
        let ico = Sphere::new(1.0).mesh().ico(3).expect("ico(3) dome mesh");
        let ico_mesh = world.resource_mut::<Assets<Mesh>>().add(ico);
        let mut kin_buf = default_kinematics_buffer(DEFAULT_KINEMATICS_CAPACITY);
        {
            let bytes = kin_buf.data.as_mut().unwrap();
            write_kinematics_slot(
                bytes,
                vehicle_kinematics_tag(0) as usize,
                vehicle_kinematics(24.0, 0.65, 0.0),
            );
            write_kinematics_slot(
                bytes,
                vehicle_barrel_slot(0).unwrap(),
                vehicle_barrel_state(0.75, 0.60, 12.0, 6.0, 0.0, 2.0),
            );
            write_kinematics_slot(
                bytes,
                vehicle_decal_slot(0, 0).unwrap(),
                impact_decal_penetration(Vec3::new(0.2, 0.3, 0.5), 3.0),
            );
            write_kinematics_slot(
                bytes,
                vehicle_decal_slot(0, 1).unwrap(),
                impact_decal_ricochet(Vec3::new(-0.2, 0.4, -0.4), 3.4),
            );
            let shield0 = field_shield_dome_tag(0) as usize;
            write_kinematics_slot(bytes, shield0, shield_color_charge(0.85));
            write_kinematics_slot(bytes, shield0 + 1, shield_hit_shockwave(Vec3::X, 0.12));
            write_kinematics_slot(bytes, shield0 + 2, shield_hit_shockwave(Vec3::NEG_Z, 0.28));
        }
        let kinematics = world
            .resource_mut::<Assets<ShaderBuffer>>()
            .add(kin_buf);

        if incident {
            // Exercise the textured roughness and both alpha-mask passes on
            // the tagged crown, alongside opaque armor and a blended shield.
            // Both slots in StandardMaterial require a 2D view. The
            // faction ORM is an array reserved for ArmorExt's own slots.
            let leaves = world
                .resource_mut::<Assets<StandardMaterial>>()
                .add(StandardMaterial {
                    base_color_texture: Some(grain.clone()),
                    metallic_roughness_texture: Some(grain.clone()),
                    alpha_mode: AlphaMode::Mask(0.42),
                    ..default()
                });
            world.spawn((
                Mesh3d(mesh.clone()),
                MeshMaterial3d(leaves),
                bevy::mesh::MeshTag(0x4c46_0018),
                Transform::from_xyz(0.0, -0.75, 0.0),
            ));
        }
        let legacy_material = world
            .resource_mut::<Assets<ArmorMaterial>>()
            .add(ArmorMaterial {
                base: StandardMaterial {
                    normal_map_texture: Some(grain.clone()),
                    ..default()
                },
                extension: ArmorExt {
                    grain: grain.clone(),
                    params: Vec4::new(1.0, 0.0, 0.0, DEFAULT_DETAIL_SCALE),
                    faction_albedo: faction_albedo.clone(),
                    faction_normal: faction_normal.clone(),
                    faction_orm: faction_orm.clone(),
                    faction_grime: faction_grime.clone(),
                    impact: SHIELD_IMPACT_IDLE,
                    kinematics: kinematics.clone(),
                    weather: DEFAULT_WEATHER,
                },
            });
        let layered_material = world
            .resource_mut::<Assets<ArmorMaterial>>()
            .add(ArmorMaterial {
                base: StandardMaterial {
                    normal_map_texture: Some(grain.clone()),
                    ..default()
                },
                extension: ArmorExt {
                    grain: grain.clone(),
                    params: Vec4::new(1.0, 1.0, 0.0, DEFAULT_DETAIL_SCALE),
                    faction_albedo: faction_albedo.clone(),
                    faction_normal: faction_normal.clone(),
                    faction_orm: faction_orm.clone(),
                    faction_grime: faction_grime.clone(),
                    impact: vehicle_kinematics(18.5, 0.75, 0.0),
                    kinematics: kinematics.clone(),
                    weather: Vec4::new(0.70, 0.76, 0.84, 0.14),
                },
            });
        let shield_material = world
            .resource_mut::<Assets<ArmorMaterial>>()
            .add(ArmorMaterial {
                base: StandardMaterial {
                    alpha_mode: AlphaMode::Blend,
                    base_color: Color::srgba(0.32, 0.88, 1.0, 0.54),
                    emissive: LinearRgba::rgb(0.65, 3.45, 5.40),
                    cull_mode: None,
                    double_sided: true,
                    ..default()
                },
                extension: ArmorExt {
                    grain,
                    params: Vec4::new(0.0, 2.0, 0.0, 1.25),
                    faction_albedo,
                    faction_normal,
                    faction_orm,
                    faction_grime,
                    impact: Vec4::new(0.4, 0.0, 0.0, 0.18),
                    kinematics,
                    weather: DEFAULT_WEATHER,
                },
            });
        let std_blend = world
            .resource_mut::<Assets<StandardMaterial>>()
            .add(StandardMaterial {
                alpha_mode: AlphaMode::Blend,
                base_color: Color::srgba(1.0, 0.5, 0.1, 0.45),
                ..default()
            });
        let std_opaque = world
            .resource_mut::<Assets<StandardMaterial>>()
            .add(StandardMaterial {
                alpha_mode: AlphaMode::Opaque,
                base_color: Color::srgb(0.11, 0.14, 0.18),
                ..default()
            });
        {
            let mut st = world.resource_mut::<SwapState>();
            st.armor_blend = shield_material.clone();
            st.std_blend = std_blend.clone();
            st.std_opaque = std_opaque;
        }

        world.spawn((
            Mesh3d(mesh.clone()),
            MeshMaterial3d(legacy_material),
            bevy::mesh::MeshTag(vehicle_turret_tag(0)),
            Transform::from_xyz(-1.2, 0.0, 0.0),
        ));
        world.spawn((
            Mesh3d(mesh.clone()),
            MeshMaterial3d(layered_material.clone()),
            Transform::from_xyz(-0.4, 0.0, 0.0),
        ));
        world.spawn((
            Mesh3d(mesh.clone()),
            MeshMaterial3d(layered_material),
            bevy::mesh::MeshTag(vehicle_kinematics_tag(0)),
            Transform::from_xyz(-0.4, 0.9, 0.0),
        ));
        world.spawn((
            SwapProbe,
            Mesh3d(ico_mesh),
            MeshMaterial3d(shield_material),
            bevy::mesh::MeshTag(field_shield_dome_tag(0)),
            Transform::from_xyz(0.4, 0.0, 0.0),
        ));
        world.spawn((
            Mesh3d(mesh),
            MeshMaterial3d(std_blend),
            Transform::from_xyz(1.2, 0.0, 0.0),
        ));
        // Validate across ALL 3 camera pipelines:
        // 1. Non-DepthPrepass perspective camera
        // 2. DepthPrepass perspective camera
        // 3. DepthPrepass orthographic camera
        world.spawn((
            Camera3d::default(),
            Camera { order: 0, ..default() },
            RenderTarget::Image(target_plain.into()),
            Transform::from_xyz(0., 0., 4.0).looking_at(Vec3::ZERO, Vec3::Y),
        ));
        let perspective = world.spawn((
            Camera3d::default(),
            Camera { order: 1, ..default() },
            bevy::core_pipeline::prepass::DepthPrepass,
            RenderTarget::Image(target_persp_prepass.into()),
            Transform::from_xyz(0., 0.5, 4.0).looking_at(Vec3::ZERO, Vec3::Y),
        )).id();
        let ortho = world.spawn((
            Camera3d::default(),
            Camera { order: 2, ..default() },
            Projection::Orthographic(OrthographicProjection::default_3d()),
            bevy::core_pipeline::prepass::DepthPrepass,
            RenderTarget::Image(target_ortho_prepass.into()),
            Transform::from_xyz(0., 1.0, 4.0).looking_at(Vec3::ZERO, Vec3::Y),
        )).id();
        if let Some(probe) = probe {
            for id in [ortho, perspective] {
                world.entity_mut(id).insert((Msaa::Off, bevy::core_pipeline::prepass::NormalPrepass));
            }
            world.entity_mut(ortho).insert(bevy::light::EnvironmentMapLight {
                diffuse_map: probe.clone(),
                specular_map: probe,
                intensity: 1.0,
                ..default()
            });
        }
        let mut checked_incident = [false; 2];
        let mut checked_widths = [false; 2];
        let mut opaque_ok = false;
        let mut blend_plain_ok = false;
        let mut blend_depth_persp_ok = false;
        let mut blend_depth_ortho_ok = false;
        for frame in 0..20 {
            app.update();
            assert!(app.should_exit().is_none(), "renderer exited at frame {frame}");
            let cache = app.sub_app(RenderApp).world().resource::<PipelineCache>();
            for pipeline in cache.pipelines() {
                let PipelineDescriptor::RenderPipelineDescriptor(d) = &pipeline.descriptor else {
                    continue;
                };
                if let Some(frag) = &d.fragment {
                    let defs = format!("{:?}", frag.shader_defs);
                    if defs.contains("SURFACE_REFLECTION_BAND") {
                        assert!(incident && defs.contains("NORMAL_PREPASS") && defs.contains("DEPTH_PREPASS"));
                        match &pipeline.state {
                            CachedPipelineState::Ok(_) => {
                                checked_widths[usize::from(defs.contains("MAY_DISCARD"))] = true;
                            }
                            CachedPipelineState::Err(e) => panic!("material prepass: {e:?}"),
                            _ => (),
                        }
                    }
                }
                if let Some(frag) = d.fragment.as_ref().filter(|f| f.shader == SHADER) {
                    match &pipeline.state {
                        CachedPipelineState::Ok(_) => {
                            let is_blend = frag
                                .targets
                                .first()
                                .and_then(|t| t.as_ref())
                                .is_some_and(|t| t.blend.is_some());
                            let defs = format!("{:?}", frag.shader_defs);
                            let field = defs.contains("LIVE_SURFACE_LIGHTING");
                            assert!(!field || incident && !is_blend && defs.contains("DEPTH_PREPASS"));
                            if field {
                                if defs.contains("VIEW_PROJECTION_ORTHOGRAPHIC") {
                                    checked_incident[1] |= defs.contains("ENVIRONMENT_MAP");
                                } else {
                                    checked_incident[0] = true;
                                }
                            }
                            if is_blend {
                                let has_depth = defs.contains("DEPTH_PREPASS");
                                let is_ortho = defs.contains("VIEW_PROJECTION_ORTHOGRAPHIC");
                                if !has_depth {
                                    blend_plain_ok = true;
                                } else if is_ortho {
                                    blend_depth_ortho_ok = true;
                                } else {
                                    blend_depth_persp_ok = true;
                                }
                            } else {
                                opaque_ok = true;
                            }
                        }
                        CachedPipelineState::Err(e) => panic!("ArmorExt shader compilation: {e:?}"),
                        _ => (),
                    }
                }
            }
            if opaque_ok
                && (!incident || (checked_incident == [true; 2] && checked_widths == [true; 2]))
                && blend_plain_ok
                && blend_depth_persp_ok
                && blend_depth_ortho_ok
                && frame >= 15
            {
                return;
            }
        }
        panic!(
            "missing compiled ArmorExt pipelines: field={checked_incident:?} bands={checked_widths:?} opaque={opaque_ok} blend_plain={blend_plain_ok} \
             blend_depth_persp={blend_depth_persp_ok} blend_depth_ortho={blend_depth_ortho_ok}"
        );
    }
}

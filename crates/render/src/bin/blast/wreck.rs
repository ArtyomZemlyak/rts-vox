//! Persistent wreck finish, derived from the saved authoritative alive flag.
use super::*;

pub fn materials(
    clean: &[Handle<StandardMaterial>; look::FINISHES],
    assets: &mut Assets<StandardMaterial>,
) -> [Handle<StandardMaterial>; look::FINISHES] {
    clean.clone().map(|handle| {
        assets.add(cool(assets.get(&handle).unwrap().clone()))
    })
}

pub fn cool(mut material: StandardMaterial) -> StandardMaterial {
    material.base_color = Color::linear_rgb(0.45, 0.45, 0.45);
    material.metallic = 0.04;
    material.perceptual_roughness = 0.96;
    material.metallic_roughness_texture = None;
    material.emissive = LinearRgba::BLACK;
    material.emissive_texture = None;
    material
}

/// Soot, ash and exposed heat-darkened edges retain the cubic form and maps.
/// No team paint or luminous sensor survives a destroyed hull's finish.
pub fn charred(buf: &mut MeshBuf, finish: usize) {
    use look::Finish::*;
    // Use the physical substrate. Neither live team tint nor the old light
    // colour should leak into a cold wreck or a detached part of it.
    let (substrate, ash) = match look::FINISH_ALL[finish] {
        Optic | Energy | Core | Display | Smoked => (0.008, 0.13),
        Rubber | Gun | Slate => (0.014, 0.43),
        Steel | Alloy | Copper => (0.050, 0.78),
        Ivory | Enamel | Iris => (0.056, 1.0),
        Plate => (0.031, 0.87),
    };
    for i in 0..buf.pos.len() {
        let p = Vec3::from(buf.pos[i]);
        let cell = p.floor();
        let grain = (cell.dot(Vec3::new(17.1, 7.7, 23.3)).sin() * 437.1)
            .fract()
            .abs();
        let patch = (p.dot(Vec3::new(0.17, 0.11, 0.23)).sin() * 0.5 + 0.5).powi(2);
        let n = Vec3::from(buf.nrm[i]);
        let bevel = 1.0 - n.abs().max_element();
        let deposit = (0.014 + patch * 0.030 + grain * 0.014) * (0.67 + 0.67 * n.y.max(0.0));
        let c = (substrate + ash * (deposit + bevel * 0.047)).min(0.14);
        buf.col[i] = [c, c * 0.91, c * 0.78, 1.0];
    }
    render::model::finish_damage(buf, true);
}

/// Heat-darkened soot & warm ash multiplier for `VXM2` PBR surfaces whose baked
/// `albedo` texture already carries physical metal/paint reflectance (unlike
/// white procedural tile finishes where vertex colour is the sole albedo).
pub fn charred_pbr(buf: &mut MeshBuf) {
    for i in 0..buf.pos.len() {
        let p = Vec3::from(buf.pos[i]);
        let cell = p.floor();
        let grain = (cell.dot(Vec3::new(17.1, 7.7, 23.3)).sin() * 437.1)
            .fract()
            .abs();
        let patch = (p.dot(Vec3::new(0.17, 0.11, 0.23)).sin() * 0.5 + 0.5).powi(2);
        let n = Vec3::from(buf.nrm[i]);
        let bevel = 1.0 - n.abs().max_element();
        let soot = (0.48 + patch * 0.22 + grain * 0.08 + n.y.max(0.0) * 0.12 + bevel * 0.08)
            .clamp(0.42, 0.90);
        buf.col[i] = [soot, soot * 0.94, soot * 0.88, 1.0];
    }
    // Shell-only ranges are the original, pre-transform fracture weights.
    for (span, weight) in &buf.scars {
        for col in &mut buf.col[span.clone()] {
            render::model::pbr_cut::scorch(col, *weight);
        }
    }
}

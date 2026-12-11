use modding::map_studio::{self, Brush, BrushShape, Feature, ObjectRecipe};
use modding::range::{RangeLayout, RangeUnitKind};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StudioTool {
    Brush(Brush),
    Feature(Feature),
    Object(ObjectRecipe),
    Unit(RangeUnitKind),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct State {
    pub active: bool,
    pub shape: BrushShape,
    pub radius: i32,
    pub strength: i32,
    pub material: u16,
    pub seed: u32,
}
impl Default for State {
    fn default() -> Self {
        Self {
            active: false,
            shape: BrushShape::Circle,
            radius: 128,
            strength: 32,
            material: 7,
            seed: 1,
        }
    }
}

pub fn apply(
    layout: &mut RangeLayout,
    tool: StudioTool,
    at: [i32; 2],
    state: &State,
) -> Result<(), String> {
    match tool {
        StudioTool::Brush(brush) => map_studio::apply_brush(
            layout,
            brush,
            state.shape,
            at,
            state.radius,
            state.strength,
            state.material,
            state.seed,
        ),
        StudioTool::Feature(feature) => map_studio::generate_feature(
            layout,
            feature,
            at,
            state.radius,
            state.strength,
            state.seed,
        ),
        StudioTool::Object(recipe) => map_studio::stamp_object(layout, recipe, at, state.seed),
        StudioTool::Unit(_) => Err("unit placement uses the checked Workshop preview".into()),
    }
}

pub fn apply_stroke(
    layout: &mut RangeLayout,
    tool: StudioTool,
    from: [i32; 2],
    to: [i32; 2],
    state: &State,
) -> Result<(), String> {
    if !matches!(tool, StudioTool::Brush(_)) {
        return apply(layout, tool, to, state);
    }
    let delta = [to[0] - from[0], to[1] - from[1]];
    let distance = delta[0].abs().max(delta[1].abs());
    let spacing = (state.radius / 2).max(16);
    let steps = (distance / spacing).clamp(1, 128);
    for step in 0..=steps {
        let at = [
            from[0] + delta[0] * step / steps,
            from[1] + delta[1] * step / steps,
        ];
        apply(layout, tool, at, state)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dragged_raise_brush_leaves_no_gap_and_is_repeatable() {
        let state = State::default();
        let mut a = map_studio::plain(2048, 80).unwrap();
        let mut b = a.clone();
        for layout in [&mut a, &mut b] {
            apply_stroke(
                layout,
                StudioTool::Brush(Brush::Raise),
                [512, 512],
                [768, 512],
                &state,
            )
            .unwrap();
        }
        assert_eq!(a, b);
        for x in [512, 640, 768] {
            assert!(a.heightfield.as_ref().unwrap().height(x, 512).unwrap() > 80);
        }
    }
}

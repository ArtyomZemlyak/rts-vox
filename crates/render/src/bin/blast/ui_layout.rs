//! Reuse Bevy's measured replay panels between UI changes.
use super::*;
use bevy::ecs::system::SystemParam;
use bevy::ui::{
    ComputedStackIndex, ComputedUiRenderTargetInfo, ContentSize, IgnoreScroll, LayoutConfig,
    UiSystems,
};

pub(super) fn install(app: &mut App) {
    app.configure_sets(PostUpdate, UiSystems::Layout.run_if(needs_layout))
        .configure_sets(PostUpdate, UiSystems::Stack.run_if(needs_stack));
}

/// Use on boxes whose geometry does not depend on font or image measurement.
#[derive(Component)]
pub(super) struct FixedContentBox;

fn needs_layout(lab: Res<laboratory::Laboratory>, mut inputs: LayoutInputs) -> bool {
    !lab.watching_training_replay() || inputs.changed()
}

fn needs_stack(lab: Res<laboratory::Laboratory>, mut inputs: StackInputs) -> bool {
    !lab.watching_training_replay() || inputs.changed()
}

#[derive(SystemParam)]
struct StackInputs<'w, 's> {
    // Bevy's stack walks the node hierarchy and sorts roots and siblings by
    // depth. Text, visibility and layout updates leave that ordering intact.
    changed: Query<
        'w,
        's,
        (),
        (
            Or<(With<Node>, With<ComputedStackIndex>)>,
            Or<(
                Added<Node>,
                Added<ComputedStackIndex>,
                Changed<ZIndex>,
                Changed<GlobalZIndex>,
                Changed<Children>,
                Changed<ChildOf>,
            )>,
        ),
    >,
    removed_nodes: RemovedComponents<'w, 's, Node>,
    removed_indices: RemovedComponents<'w, 's, ComputedStackIndex>,
    removed_z: RemovedComponents<'w, 's, ZIndex>,
    removed_global_z: RemovedComponents<'w, 's, GlobalZIndex>,
    removed_children: RemovedComponents<'w, 's, Children>,
    removed_parent: RemovedComponents<'w, 's, ChildOf>,
}

impl StackInputs<'_, '_> {
    fn changed(&mut self) -> bool {
        let removed = !(self.removed_nodes.is_empty()
            && self.removed_indices.is_empty()
            && self.removed_z.is_empty()
            && self.removed_global_z.is_empty()
            && self.removed_children.is_empty()
            && self.removed_parent.is_empty());
        self.removed_nodes.clear();
        self.removed_indices.clear();
        self.removed_z.clear();
        self.removed_global_z.clear();
        self.removed_children.clear();
        self.removed_parent.clear();
        removed || !self.changed.is_empty()
    }
}

#[derive(SystemParam)]
struct LayoutInputs<'w, 's> {
    // Inputs read by Bevy 0.19's ui_layout_system after UI content and target
    // propagation. Text and image measurement update ContentSize in Content.
    changed: Query<
        'w,
        's,
        (),
        (
            With<Node>,
            Or<(
                Changed<Node>,
                (Changed<ContentSize>, Without<FixedContentBox>),
                Changed<ComputedUiRenderTargetInfo>,
                Changed<UiTransform>,
                Changed<LayoutConfig>,
                Changed<Outline>,
                Changed<ScrollPosition>,
                Changed<IgnoreScroll>,
                Changed<Children>,
                Changed<ChildOf>,
            )>,
        ),
    >,
    removed_nodes: RemovedComponents<'w, 's, Node>,
    removed_children: RemovedComponents<'w, 's, Children>,
    removed_parent: RemovedComponents<'w, 's, ChildOf>,
    removed_rounding: RemovedComponents<'w, 's, LayoutConfig>,
    removed_outlines: RemovedComponents<'w, 's, Outline>,
    removed_scroll: RemovedComponents<'w, 's, ScrollPosition>,
    removed_sticky: RemovedComponents<'w, 's, IgnoreScroll>,
}

impl LayoutInputs<'_, '_> {
    fn changed(&mut self) -> bool {
        let removed = !(self.removed_nodes.is_empty()
            && self.removed_children.is_empty()
            && self.removed_parent.is_empty()
            && self.removed_rounding.is_empty()
            && self.removed_outlines.is_empty()
            && self.removed_scroll.is_empty()
            && self.removed_sticky.is_empty());
        self.removed_nodes.clear();
        self.removed_children.clear();
        self.removed_parent.clear();
        self.removed_rounding.clear();
        self.removed_outlines.clear();
        self.removed_scroll.clear();
        self.removed_sticky.clear();
        removed || !self.changed.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::schedule::ScheduleLabel;
    use bevy::ui::{UiGlobalTransform, UiPlugin};
    use std::sync::atomic::AtomicUsize;

    #[derive(ScheduleLabel, Clone, Copy, Debug, Eq, PartialEq, Hash)]
    struct MeasureLayout;
    #[derive(ScheduleLabel, Clone, Copy, Debug, Eq, PartialEq, Hash)]
    struct MeasureStack;
    #[derive(Resource, Default)]
    struct Runs(AtomicUsize);

    fn count_layout_runs(mut changes: LayoutInputs, runs: Res<Runs>) -> bool {
        let changed = changes.changed();
        runs.0.fetch_add(usize::from(changed), Ordering::Relaxed);
        changed
    }

    fn update_layout(app: &mut App) -> usize {
        app.world_mut().run_schedule(MeasureLayout);
        app.world().resource::<Runs>().0.load(Ordering::Relaxed)
    }

    #[test]
    fn stack_reuses_style_changes_and_rechecks_depth_and_hierarchy() {
        let mut app = App::new();
        app.init_resource::<Runs>().add_systems(
            MeasureStack,
            |mut inputs: StackInputs, runs: Res<Runs>| {
                runs.0.fetch_add(usize::from(inputs.changed()), Ordering::Relaxed);
            },
        );
        let root = app.world_mut().spawn(Node::default()).id();
        let child = app.world_mut().spawn((Node::default(), ChildOf(root))).id();
        let update = |app: &mut App| {
            app.world_mut().run_schedule(MeasureStack);
            app.world().resource::<Runs>().0.load(Ordering::Relaxed)
        };
        assert_eq!(update(&mut app), 1);
        assert_eq!(update(&mut app), 1);
        app.world_mut().get_mut::<Node>(child).unwrap().width = px(25.);
        assert_eq!(update(&mut app), 1);
        app.world_mut().entity_mut(child).insert(ZIndex(1));
        assert_eq!(update(&mut app), 2);
        app.world_mut().entity_mut(child).insert(GlobalZIndex(5));
        assert_eq!(update(&mut app), 3);
        app.world_mut().entity_mut(child).remove::<GlobalZIndex>();
        assert_eq!(update(&mut app), 4);
        app.world_mut().entity_mut(child).remove::<ChildOf>();
        assert_eq!(update(&mut app), 5);
        app.world_mut().despawn(child);
        assert_eq!(update(&mut app), 6);
        assert_eq!(update(&mut app), 6);
    }

    #[test]
    fn layout_reuses_idle_frames_and_recomputes_after_style_transform_and_hierarchy_changes() {
        let mut app = App::new();
        app.add_plugins(UiPlugin)
            .init_resource::<Runs>()
            .init_resource::<bevy::text::FontCx>()
            .add_systems(
                MeasureLayout,
                bevy::ui::ui_layout_system.run_if(count_layout_runs),
            );
        let parent = app
            .world_mut()
            .spawn(Node {
                width: px(100),
                height: px(60),
                ..default()
            })
            .id();
        let node = app
            .world_mut()
            .spawn((
                ChildOf(parent),
                ContentSize::default(),
                FixedContentBox,
                Node {
                    width: px(40),
                    height: px(20),
                    ..default()
                },
            ))
            .id();
        assert_eq!(update_layout(&mut app), 1);
        assert_eq!(
            app.world().get::<ComputedNode>(node).unwrap().size(),
            Vec2::new(40., 20.)
        );
        assert_eq!(update_layout(&mut app), 1);
        app.world_mut().get_mut::<ContentSize>(node).unwrap().set_changed();
        assert_eq!(update_layout(&mut app), 1);

        app.world_mut().get_mut::<Node>(node).unwrap().width = px(50);
        assert_eq!(update_layout(&mut app), 2);
        assert_eq!(app.world().get::<ComputedNode>(node).unwrap().size().x, 50.);
        let before = app
            .world()
            .get::<UiGlobalTransform>(node)
            .unwrap()
            .translation;
        app.world_mut()
            .get_mut::<UiTransform>(node)
            .unwrap()
            .translation = Val2::new(px(12), px(6));
        assert_eq!(update_layout(&mut app), 3);
        assert_eq!(
            app.world()
                .get::<UiGlobalTransform>(node)
                .unwrap()
                .translation
                - before,
            Vec2::new(12., 6.)
        );

        app.world_mut().entity_mut(node).remove::<ChildOf>();
        assert_eq!(update_layout(&mut app), 4);
        app.world_mut().despawn(node);
        assert_eq!(update_layout(&mut app), 5);
        assert_eq!(update_layout(&mut app), 5);
    }
}

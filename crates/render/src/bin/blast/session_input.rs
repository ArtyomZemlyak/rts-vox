//! Pure, unit-testable session keyboard guards and window title formatting.
//!
//! Keeps solo-range hotkeys (`R`, `Enter`, `1`/`2`/`3`/`C`, `W`/`P`/`B`/`T`,
//! bare `Escape` exit) strictly isolated from live battle sessions so players
//! can never wipe an active match, hijack camera focus onto enemy units, or
//! close the client on an accidental keypress.
use bevy::prelude::*;
use modding::explosion::Delivery;
use modding::range::RangeUnitKind;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SceneRequest {
    Reset,
    Reload,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Context {
    pub battle_mode: bool,
    pub pilot_active: bool,
    pub pilot_consumed_escape: bool,
    pub workshop_editing: bool,
    pub rail_planning: bool,
    pub lab_active: bool,
    pub has_layout_file: bool,
    pub has_selection: bool,
    pub ui_scene_request: Option<SceneRequest>,
}

impl Context {
    #[inline]
    pub(super) fn solo_range_keys(self) -> bool {
        !self.battle_mode && !self.pilot_active && !self.lab_active
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum EscapeEffect {
    None,
    ExitApp,
    ClearSelection,
    TogglePause,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ShortcutsOutcome {
    pub quit_requested: bool,
    pub escape: EscapeEffect,
    pub toggle_pause: bool,
    pub view_override: Option<u8>,
    pub reload_from_disk: bool,
    pub reset_scene: bool,
    pub delivery_blast: bool,
    pub cycle_weapon_tier: bool,
    pub cycle_power: bool,
    pub toggle_uncovered: bool,
    pub toggle_unit_kind: bool,
}

/// Evaluate session-level shortcuts for the current frame without side effects.
pub(super) fn evaluate(keys: &ButtonInput<KeyCode>, ctx: Context, gas_ready: bool) -> ShortcutsOutcome {
    let ctrl = keys.pressed(KeyCode::ControlLeft) || keys.pressed(KeyCode::ControlRight);
    let quit_requested = ctrl && keys.just_pressed(KeyCode::KeyQ);
    let mut out = ShortcutsOutcome {
        quit_requested,
        escape: EscapeEffect::None,
        toggle_pause: false,
        view_override: None,
        reload_from_disk: false,
        reset_scene: false,
        delivery_blast: false,
        cycle_weapon_tier: false,
        cycle_power: false,
        toggle_uncovered: false,
        toggle_unit_kind: false,
    };
    if quit_requested {
        return out;
    }

    let bare_escape =
        keys.just_pressed(KeyCode::Escape) && !ctx.pilot_consumed_escape && !ctx.rail_planning;
    if !gas_ready {
        if !ctx.battle_mode && !ctx.lab_active && bare_escape {
            out.escape = EscapeEffect::ExitApp;
        }
        return out;
    }

    if bare_escape {
        out.escape = if ctx.battle_mode {
            if ctx.has_selection {
                EscapeEffect::ClearSelection
            } else {
                EscapeEffect::TogglePause
            }
        } else if ctx.lab_active {
            // Laboratory owns its own Escape modal/training cancellation.
            EscapeEffect::None
        } else {
            EscapeEffect::ExitApp
        };
    }

    if !ctx.workshop_editing && !ctx.lab_active && keys.just_pressed(KeyCode::Space) {
        out.toggle_pause = true;
    }

    let solo = ctx.solo_range_keys();
    if solo && !ctx.workshop_editing && !ctx.rail_planning {
        if keys.just_pressed(KeyCode::Digit1) {
            out.view_override = Some(1);
        }
        if keys.just_pressed(KeyCode::Digit2) {
            out.view_override = Some(2);
        }
        if keys.just_pressed(KeyCode::Digit3) {
            out.view_override = Some(3);
        }
        if keys.just_pressed(KeyCode::KeyC) {
            out.view_override = Some(0);
        }
    }

    if ctx.ui_scene_request == Some(SceneRequest::Reload)
        || (solo && !ctx.workshop_editing && keys.just_pressed(KeyCode::F5))
    {
        out.reload_from_disk = true;
        out.reset_scene = true;
    }
    if ctx.ui_scene_request == Some(SceneRequest::Reset) {
        out.reset_scene = true;
    }
    if solo && keys.just_pressed(KeyCode::KeyW) {
        out.delivery_blast = true;
        out.cycle_weapon_tier = true;
        out.reset_scene = true;
    }
    if solo && keys.just_pressed(KeyCode::KeyP) {
        out.cycle_power = true;
    }
    if solo && !ctx.workshop_editing && ctx.has_layout_file && keys.just_pressed(KeyCode::KeyB) {
        out.toggle_uncovered = true;
        out.reset_scene = true;
    }
    if solo && !ctx.workshop_editing && ctx.has_layout_file && keys.just_pressed(KeyCode::KeyT) {
        out.toggle_unit_kind = true;
        out.reset_scene = true;
    }
    if solo
        && !ctx.workshop_editing
        && !ctx.rail_planning
        && (keys.just_pressed(KeyCode::KeyR) || keys.just_pressed(KeyCode::Enter))
    {
        out.reset_scene = true;
    }
    out
}

pub(super) fn next_weapon_tier(energy: bool, anni: bool) -> (bool, bool) {
    match (energy, anni) {
        (false, _) => (true, false),
        (true, false) => (true, true),
        (true, true) => (false, false),
    }
}

pub(super) fn toggled_unit_kind(current: Option<RangeUnitKind>) -> Option<RangeUnitKind> {
    Some(if current == Some(RangeUnitKind::Strider) {
        RangeUnitKind::Tank
    } else {
        RangeUnitKind::Strider
    })
}

pub(super) fn next_delivery(outcome: ShortcutsOutcome, current: Delivery) -> Delivery {
    if outcome.delivery_blast {
        Delivery::Blast
    } else {
        current
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct TitleState<'a> {
    pub studio_active: bool,
    pub lab_active: bool,
    pub lab_scale_label: Option<&'a str>,
    pub frontier_active: bool,
    pub battle_mode: bool,
    pub editing: bool,
    pub paused: bool,
    pub fps: f32,
    pub pt_tag: &'a str,
}

pub(super) fn format_window_title(state: TitleState<'_>) -> String {
    let mode_label = if state.studio_active {
        "Студия карт"
    } else if state.lab_active {
        "Лаборатория"
    } else if state.frontier_active {
        "Борьба за жилы"
    } else if state.battle_mode {
        "Бой"
    } else {
        "Полигон"
    };
    let status_owned;
    let status = if state.editing {
        "РЕДАКТОР"
    } else if state.paused {
        "ПАУЗА"
    } else if let Some(scale) = state.lab_scale_label.filter(|_| state.lab_active) {
        status_owned = format!("ЛАБ {scale}");
        status_owned.as_str()
    } else {
        "1×"
    };
    format!(
        "RTS VOX — {mode_label} | {status} | {:.0} FPS{}",
        state.fps, state.pt_tag
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn battle_ctx() -> Context {
        Context {
            battle_mode: true,
            pilot_active: false,
            pilot_consumed_escape: false,
            workshop_editing: false,
            rail_planning: false,
            lab_active: false,
            has_layout_file: true,
            has_selection: false,
            ui_scene_request: None,
        }
    }

    #[test]
    fn laboratory_escape_and_solo_keys_never_leak_and_ui_buttons_override_keyboard_guards() {
        let mut keys = ButtonInput::<KeyCode>::default();
        keys.press(KeyCode::Escape);
        let lab_ctx = Context {
            battle_mode: false,
            lab_active: true,
            ..battle_ctx()
        };
        assert_eq!(evaluate(&keys, lab_ctx, true).escape, EscapeEffect::None);
        assert_eq!(evaluate(&keys, lab_ctx, false).escape, EscapeEffect::None);

        // Laboratory (both non-battle and battle specimens) isolates solo-range hotkeys, F5, and Space.
        for battle_mode in [false, true] {
            let ctx = Context {
                battle_mode,
                lab_active: true,
                ..battle_ctx()
            };
            for key in [
                KeyCode::KeyR,
                KeyCode::Enter,
                KeyCode::F5,
                KeyCode::Space,
                KeyCode::Digit1,
                KeyCode::Digit2,
                KeyCode::Digit3,
                KeyCode::KeyC,
                KeyCode::KeyW,
                KeyCode::KeyP,
                KeyCode::KeyB,
                KeyCode::KeyT,
            ] {
                let mut k = ButtonInput::<KeyCode>::default();
                k.press(key);
                let out = evaluate(&k, ctx, true);
                assert!(!out.reset_scene, "Lab leaked reset on {key:?} (battle={battle_mode})");
                assert!(!out.reload_from_disk, "Lab leaked reload on {key:?} (battle={battle_mode})");
                assert!(!out.toggle_pause, "Lab leaked pause on {key:?} (battle={battle_mode})");
                assert_eq!(out.view_override, None, "Lab leaked view on {key:?}");
                assert!(!out.cycle_power && !out.cycle_weapon_tier && !out.toggle_uncovered && !out.toggle_unit_kind);
            }
        }

        let empty = ButtonInput::<KeyCode>::default();
        let reset_out = evaluate(
            &empty,
            Context {
                battle_mode: true,
                workshop_editing: true,
                ui_scene_request: Some(SceneRequest::Reset),
                ..battle_ctx()
            },
            true,
        );
        assert!(reset_out.reset_scene);
        assert!(!reset_out.reload_from_disk);

        let reload_out = evaluate(
            &empty,
            Context {
                battle_mode: true,
                workshop_editing: true,
                ui_scene_request: Some(SceneRequest::Reload),
                ..battle_ctx()
            },
            true,
        );
        assert!(reload_out.reset_scene);
        assert!(reload_out.reload_from_disk);
    }

    fn solo_ctx() -> Context {
        Context {
            battle_mode: false,
            ..battle_ctx()
        }
    }

    #[test]
    fn battle_never_resets_on_r_enter_or_f5_and_never_hijacks_camera_on_123c() {
        for key in [
            KeyCode::KeyR,
            KeyCode::Enter,
            KeyCode::F5,
            KeyCode::Digit1,
            KeyCode::Digit2,
            KeyCode::Digit3,
            KeyCode::KeyC,
            KeyCode::KeyW,
            KeyCode::KeyP,
            KeyCode::KeyB,
            KeyCode::KeyT,
        ] {
            let mut keys = ButtonInput::<KeyCode>::default();
            keys.press(key);
            let out = evaluate(&keys, battle_ctx(), true);
            assert!(!out.reset_scene, "{key:?} must never reset an active battle");
            assert!(!out.reload_from_disk, "{key:?} must not reload during battle");
            assert_eq!(out.view_override, None, "{key:?} must not hijack battle camera");
            assert!(!out.quit_requested);
        }
    }

    #[test]
    fn battle_escape_clears_selection_then_pauses_never_exits_while_ctrl_q_exits() {
        let mut keys = ButtonInput::<KeyCode>::default();
        keys.press(KeyCode::Escape);

        let mut ctx = battle_ctx();
        ctx.has_selection = true;
        assert_eq!(evaluate(&keys, ctx, true).escape, EscapeEffect::ClearSelection);

        ctx.has_selection = false;
        assert_eq!(evaluate(&keys, ctx, true).escape, EscapeEffect::TogglePause);
        // Even before GPU readiness, bare Escape does not silently terminate a battle.
        assert_eq!(evaluate(&keys, ctx, false).escape, EscapeEffect::None);

        // Ctrl+Q cleanly exits in any state.
        let mut quit_keys = ButtonInput::<KeyCode>::default();
        quit_keys.press(KeyCode::ControlLeft);
        quit_keys.press(KeyCode::KeyQ);
        assert!(evaluate(&quit_keys, ctx, true).quit_requested);
        assert!(evaluate(&quit_keys, ctx, false).quit_requested);
    }

    #[test]
    fn solo_range_keeps_quick_reset_and_camera_shortcuts() {
        for (key, expected_view) in [
            (KeyCode::Digit1, Some(1)),
            (KeyCode::Digit2, Some(2)),
            (KeyCode::Digit3, Some(3)),
            (KeyCode::KeyC, Some(0)),
        ] {
            let mut keys = ButtonInput::<KeyCode>::default();
            keys.press(key);
            assert_eq!(evaluate(&keys, solo_ctx(), true).view_override, expected_view);
        }
        for key in [KeyCode::KeyR, KeyCode::Enter] {
            let mut keys = ButtonInput::<KeyCode>::default();
            keys.press(key);
            assert!(evaluate(&keys, solo_ctx(), true).reset_scene);
        }
    }

    #[test]
    fn window_title_reflects_actual_mode_without_legacy_forest_range_leak() {
        let title = format_window_title(TitleState {
            studio_active: false,
            lab_active: false,
            lab_scale_label: None,
            frontier_active: true,
            battle_mode: true,
            editing: false,
            paused: false,
            fps: 144.0,
            pt_tag: "",
        });
        assert!(!title.contains("FOREST RANGE"));
        assert_eq!(title, "RTS VOX — Борьба за жилы | 1× | 144 FPS");

        let studio = format_window_title(TitleState {
            studio_active: true,
            lab_active: false,
            lab_scale_label: None,
            frontier_active: false,
            battle_mode: false,
            editing: true,
            paused: true,
            fps: 60.0,
            pt_tag: " · PT",
        });
        assert_eq!(studio, "RTS VOX — Студия карт | РЕДАКТОР | 60 FPS · PT");
    }
}

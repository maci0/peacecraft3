//! Sound-preference checkboxes (`UnitCheckBox` -> `unit`, `SubtitlesCheckBox` -> `subtitles`).
//!
//! Source keys come from `docs/re-notes/original-options-initialization.md`:
//! - `unit` gates the `campaign_ack` producer.
//! - `subtitles` gates `SetCinematicScene` speaker/text publication in
//!   `campaign_messages` when `ForceCinematicSubtitles` is not nonzero
//!   (`docs/re-notes/subtitles-option-consumer.md`).
//!
//! Fallbacks are read from the selected client's descriptor table at runtime;
//! no default value is copied here.

use super::*;
use pcx_play::options_defaults::Defaults;

pub(crate) const UNIT_TOGGLE: &str = "UnitCheckBox";
pub(crate) const UNIT_KEY: &str = "unit";
pub(crate) const SUBTITLES_TOGGLE: &str = "SubtitlesCheckBox";
pub(crate) const SUBTITLES_KEY: &str = "subtitles";

pub(crate) const CONTROLS: [(&str, &str); 2] =
    [(UNIT_TOGGLE, UNIT_KEY), (SUBTITLES_TOGGLE, SUBTITLES_KEY)];

pub(crate) fn supports(name: &str) -> bool {
    CONTROLS.iter().any(|(control, _)| *control == name)
}

fn key_for(name: &str) -> Option<&'static str> {
    CONTROLS
        .iter()
        .find(|(control, _)| *control == name)
        .map(|(_, key)| *key)
}

/// Whether the applied `unit` preference enables the campaign_ack producer.
/// Absent applied state (no saved pref, no source seed yet) means enabled:
/// the original default is `1` in the qualified client, and an unseeded
/// checkbox must not silence voices. Only an explicit applied `false` gates.
pub(crate) fn unit_voices_enabled(settings: Option<&Settings>) -> bool {
    settings
        .and_then(|s| s.toggles.get(UNIT_TOGGLE))
        .copied()
        .unwrap_or(true)
}

/// Effective `SetCinematicScene` subtitle visibility matching native `0x5f3290`
/// (`docs/re-notes/subtitles-option-consumer.md`):
/// - `ForceCinematicSubtitles(true)` (nonzero) wins over preference/fallback.
/// - Otherwise (`None` or `Some(false)`), consult the applied
///   `SubtitlesCheckBox` toggle (draft never gates).
/// - If no applied toggle exists, derive the default from the selected client's
///   `subtitles` descriptor fallback via `fallback`. Errors propagate instead
///   of inventing a default.
pub(crate) fn effective_subtitles(
    force_override: Option<bool>,
    applied: Option<&Settings>,
    fallback: impl FnOnce() -> Result<bool, String>,
) -> Result<bool, String> {
    if force_override == Some(true) {
        return Ok(true);
    }
    if let Some(enabled) = applied
        .and_then(|s| s.toggles.get(SUBTITLES_TOGGLE))
        .copied()
    {
        return Ok(enabled);
    }
    fallback()
}

/// Source fallback for one sound-preference descriptor key: only exact `0`/`1` admitted.
fn key_default(
    image: &[u8],
    origin: pcx_play::scripts::AssetIdentity,
    key: &str,
) -> Result<bool, String> {
    let defaults = Defaults::discover(image, origin, crate::campaign_game_input::DISCOVERY)
        .map_err(|e| e.to_string())?;
    let raw = defaults
        .get(key)
        .ok_or_else(|| format!("{key} preference key is absent from the descriptor table"))?
        .fallback;
    checkbox(key, raw)
}

/// Source fallback for the `unit` descriptor: only exact `0`/`1` admitted.
#[cfg(test)]
pub(crate) fn unit_default(
    image: &[u8],
    origin: pcx_play::scripts::AssetIdentity,
) -> Result<bool, String> {
    key_default(image, origin, UNIT_KEY)
}

/// Source fallback for the `subtitles` descriptor: only exact `0`/`1` admitted.
pub(crate) fn subtitles_default(
    image: &[u8],
    origin: pcx_play::scripts::AssetIdentity,
) -> Result<bool, String> {
    key_default(image, origin, SUBTITLES_KEY)
}

/// Source fallbacks for all supported sound-preference checkboxes, read in one
/// descriptor-table pass over the selected client image.
pub(crate) fn defaults(
    image: &[u8],
    origin: pcx_play::scripts::AssetIdentity,
) -> Result<std::collections::BTreeMap<String, bool>, String> {
    let discovered = Defaults::discover(image, origin, crate::campaign_game_input::DISCOVERY)
        .map_err(|e| e.to_string())?;
    let mut out = std::collections::BTreeMap::new();
    for (control, key) in CONTROLS {
        let raw = discovered
            .get(key)
            .ok_or_else(|| {
                format!("{control}: {key} preference key is absent from the descriptor table")
            })?
            .fallback;
        out.insert(
            control.to_string(),
            checkbox(key, raw).map_err(|e| format!("{control}: {e}"))?,
        );
    }
    Ok(out)
}

fn checkbox(key: &str, raw: &[u8]) -> Result<bool, String> {
    match raw {
        b"0" => Ok(false),
        b"1" => Ok(true),
        _ => Err(format!(
            "{key} fallback is outside the zero/one checkbox profile"
        )),
    }
}

pub(crate) fn attach(
    commands: &mut Commands,
    entity: Entity,
    control: &SettingControl,
    nav: &mut Navigation,
    seed: bool,
) -> Result<(), String> {
    if !matches!(control.widget, Widget::Checkbox) || key_for(&control.name).is_none() {
        return Err("incompatible sound-preference control".into());
    }
    let applied = *nav
        .applied
        .toggles
        .entry(control.name.clone())
        .or_insert(seed);
    let draft = *nav
        .draft
        .toggles
        .entry(control.name.clone())
        .or_insert(applied);
    commands.entity(entity).insert(Checkbox);
    if draft {
        commands.entity(entity).insert(Checked);
    } else {
        commands.entity(entity).remove::<Checked>();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absent_applied_state_keeps_voices_enabled_only_explicit_false_gates() {
        assert!(unit_voices_enabled(None));
        assert!(unit_voices_enabled(Some(&Settings::default())));
        let mut s = Settings::default();
        s.toggles.insert(UNIT_TOGGLE.into(), true);
        assert!(unit_voices_enabled(Some(&s)));
        s.toggles.insert(UNIT_TOGGLE.into(), false);
        assert!(!unit_voices_enabled(Some(&s)));
    }

    /// Ignored derivation gate against the selected original client image.
    /// `unit_default` reads the `unit` fallback from the executable's
    /// descriptor table; the expected value is NOT asserted here (no copied
    /// default). The gate only proves the 0/1 derivation runs against the
    /// real image and reports the derived value for review.
    /// Run: `PEACECRAFT3_LEGACY_DIR=<Legacy install> cargo test -p
    /// peacecraft3 --bin peacecraft3 -- unit_default_derives`.

    #[test]
    #[ignore = "explicit original-client gate: requires PEACECRAFT3_LEGACY_DIR with the selected Legacy Warcraft III.exe"]
    fn unit_default_derives_zero_or_one_from_the_original_client() {
        let install = std::path::PathBuf::from(
            std::env::var_os("PEACECRAFT3_LEGACY_DIR")
                .expect("set PEACECRAFT3_LEGACY_DIR to the selected Legacy install"),
        );
        let image = std::fs::read(install.join("Warcraft III.exe")).unwrap();
        let derived = unit_default(
            &image,
            pcx_play::scripts::AssetIdentity {
                source: install.join("Warcraft III.exe").display().to_string(),
                edition: "selected menu client".into(),
                version: "reviewed Legacy 1.29.2.9231 unit-sound profile".into(),
            },
        )
        .expect("unit fallback must derive a 0/1 checkbox value from the client image");
        println!("derived unit_default from selected client: {derived}");
    }

    #[test]
    fn subtitles_join_matches_preview() {
        assert_eq!(
            crate::menu_settings::preview::join_for_test(SUBTITLES_TOGGLE),
            Some(SUBTITLES_KEY)
        );
        // UnitCheckBox was already moved out of the read-only preview join table.
        assert_eq!(
            crate::menu_settings::preview::join_for_test(UNIT_TOGGLE),
            None
        );
    }

    #[test]
    fn checkbox_profile_is_exact_zero_or_one() {
        assert_eq!(checkbox(UNIT_KEY, b"0"), Ok(false));
        assert_eq!(checkbox(UNIT_KEY, b"1"), Ok(true));
        assert_eq!(checkbox(SUBTITLES_KEY, b"0"), Ok(false));
        assert_eq!(checkbox(SUBTITLES_KEY, b"1"), Ok(true));
        for raw in [b"" as &[u8], b"2", b"true", b" 1"] {
            assert!(checkbox(UNIT_KEY, raw).is_err(), "{raw:?}");
            assert!(checkbox(SUBTITLES_KEY, raw).is_err(), "{raw:?}");
        }
    }

    #[test]
    fn effective_subtitles_follows_force_then_applied_then_fallback() {
        let mut applied_on = Settings::default();
        applied_on.toggles.insert(SUBTITLES_TOGGLE.into(), true);
        let mut applied_off = Settings::default();
        applied_off.toggles.insert(SUBTITLES_TOGGLE.into(), false);
        let fail_if_called = || -> Result<bool, String> {
            panic!("fallback must not be consulted when force=true or applied is set")
        };

        // Force nonzero overrides applied false and fallback.
        assert_eq!(
            effective_subtitles(Some(true), Some(&applied_off), fail_if_called),
            Ok(true)
        );
        assert_eq!(
            effective_subtitles(Some(true), None, fail_if_called),
            Ok(true)
        );

        // Force None or Some(false) consults applied preference.
        for force in [None, Some(false)] {
            assert_eq!(
                effective_subtitles(force, Some(&applied_on), fail_if_called),
                Ok(true)
            );
            assert_eq!(
                effective_subtitles(force, Some(&applied_off), fail_if_called),
                Ok(false)
            );
            // Absent applied state defers to caller-supplied descriptor fallback.
            assert_eq!(effective_subtitles(force, None, || Ok(false)), Ok(false));
            assert_eq!(effective_subtitles(force, None, || Ok(true)), Ok(true));
            assert_eq!(
                effective_subtitles(force, Some(&Settings::default()), || Err(
                    "client image missing".into()
                )),
                Err("client image missing".into())
            );
        }
    }

    #[test]
    fn attach_refuses_unknown_or_non_checkbox_controls() {
        let mut world = World::new();
        let entity = world.spawn_empty().id();
        let mut nav = Navigation::default();
        let unknown = SettingControl {
            name: "AmbientCheckBox".into(),
            widget: Widget::Checkbox,
        };
        assert!(attach(&mut world.commands(), entity, &unknown, &mut nav, true).is_err());
        let slider = SettingControl {
            name: SUBTITLES_TOGGLE.into(),
            widget: Widget::Slider {
                min: 0.0,
                max: 1.0,
                initial: 0.0,
                step: 0.5,
            },
        };
        assert!(attach(&mut world.commands(), entity, &slider, &mut nav, false).is_err());
    }

    #[test]
    fn unit_checkbox_draft_cancel_save_and_reload() {
        let mut world = World::new();
        let control = SettingControl {
            name: UNIT_TOGGLE.into(),
            widget: Widget::Checkbox,
        };
        let entity = world.spawn_empty().id();
        let mut nav = Navigation::default();
        attach(&mut world.commands(), entity, &control, &mut nav, true).unwrap();
        world.flush();
        assert!(world.get::<Checked>(entity).is_some());
        world.entity_mut(entity).insert(control);
        world.insert_resource(nav);
        world.insert_resource(Backend::default());
        world.add_observer(super::super::checkbox_changed);
        world.trigger(bevy::ui_widgets::ValueChange {
            source: entity,
            value: false,
            is_final: true,
        });
        world.flush();
        let mut nav = world.remove_resource::<Navigation>().unwrap();
        assert!(nav.applied.toggles[UNIT_TOGGLE]);
        assert!(!nav.draft.toggles[UNIT_TOGGLE]);
        // Draft false must not gate the producer until applied.
        assert!(unit_voices_enabled(Some(&nav.applied)));
        nav.action("CancelButton");
        assert!(nav.draft.toggles[UNIT_TOGGLE]);
        nav.draft.toggles.insert(UNIT_TOGGLE.into(), false);
        assert!(
            unit_voices_enabled(Some(&nav.applied)),
            "draft must not gate"
        );
        let mut backend = world.remove_resource::<Backend>().unwrap();
        let mut saved = String::new();
        super::super::commit(&mut nav, &mut Window::default(), &mut backend, |text| {
            saved = text.into();
            Ok(())
        })
        .unwrap();
        let reloaded = super::super::decode_preferences(&saved).unwrap();
        assert!(!reloaded.settings.toggles[UNIT_TOGGLE]);
        assert!(!unit_voices_enabled(Some(&reloaded.settings)));
    }

    #[test]
    fn subtitles_checkbox_draft_cancel_save_and_reload() {
        let mut world = World::new();
        let control = SettingControl {
            name: SUBTITLES_TOGGLE.into(),
            widget: Widget::Checkbox,
        };
        let entity = world.spawn_empty().id();
        let mut nav = Navigation::default();
        attach(&mut world.commands(), entity, &control, &mut nav, false).unwrap();
        world.flush();
        assert!(world.get::<Checked>(entity).is_none());
        world.entity_mut(entity).insert(control);
        world.insert_resource(nav);
        world.insert_resource(Backend::default());
        world.add_observer(super::super::checkbox_changed);
        world.trigger(bevy::ui_widgets::ValueChange {
            source: entity,
            value: true,
            is_final: true,
        });
        world.flush();
        let mut nav = world.remove_resource::<Navigation>().unwrap();
        assert!(!nav.applied.toggles[SUBTITLES_TOGGLE]);
        assert!(nav.draft.toggles[SUBTITLES_TOGGLE]);
        // Draft true must not affect the subtitle consumer until applied.
        assert_eq!(
            effective_subtitles(None, Some(&nav.applied), || Ok(false)),
            Ok(false)
        );
        nav.action("CancelButton");
        assert!(!nav.draft.toggles[SUBTITLES_TOGGLE]);
        nav.draft.toggles.insert(SUBTITLES_TOGGLE.into(), true);
        assert_eq!(
            effective_subtitles(None, Some(&nav.applied), || Ok(false)),
            Ok(false),
            "draft must not show subtitles before Apply"
        );
        let mut backend = world.remove_resource::<Backend>().unwrap();
        let mut saved = String::new();
        super::super::commit(&mut nav, &mut Window::default(), &mut backend, |text| {
            saved = text.into();
            Ok(())
        })
        .unwrap();
        let reloaded = super::super::decode_preferences(&saved).unwrap();
        assert!(reloaded.settings.toggles[SUBTITLES_TOGGLE]);
        assert_eq!(
            effective_subtitles(None, Some(&reloaded.settings), || Ok(false)),
            Ok(true)
        );
        // Saved true overrides a false source seed when re-attached.
        let control = SettingControl {
            name: SUBTITLES_TOGGLE.into(),
            widget: Widget::Checkbox,
        };
        attach(&mut world.commands(), entity, &control, &mut nav, false).unwrap();
        world.flush();
        assert!(world.get::<Checked>(entity).is_some());
    }

    #[test]
    #[ignore = "explicit original-client gate: requires PEACECRAFT3_LEGACY_DIR with the selected Legacy Warcraft III.exe"]
    fn subtitles_default_derives_zero_or_one_from_the_original_client() {
        let install = std::path::PathBuf::from(
            std::env::var_os("PEACECRAFT3_LEGACY_DIR")
                .expect("set PEACECRAFT3_LEGACY_DIR to the selected Legacy install"),
        );
        let image = std::fs::read(install.join("Warcraft III.exe")).unwrap();
        let derived = subtitles_default(
            &image,
            pcx_play::scripts::AssetIdentity {
                source: install.join("Warcraft III.exe").display().to_string(),
                edition: "selected menu client".into(),
                version: "reviewed Legacy 1.29.2.9231 subtitles profile".into(),
            },
        )
        .expect("subtitles fallback must derive a 0/1 checkbox value from the client image");
        println!("derived subtitles_default from selected client: {derived}");
    }
}

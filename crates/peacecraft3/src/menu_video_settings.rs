//! Video-preference controls (`ShadowsMenu` -> `unitshadows`, `GammaSlider` -> `gamma`).
//!
//! `ShadowsMenu` authored `OptionsMenu.fdf` popup order (Legacy 1.29.2.9231):
//! - Index `0`: `MenuItem "OFF", -2`
//! - Index `1`: `MenuItem "ON", -2`
//!
//! Descriptor `0xe68cc0` (`unitshadows`) supplies the executable fallback (`1` = ON).
//!
//! `GammaSlider` (`0..100`, descriptor `0xe68c20` fallback `30`) feeds
//! `CGxDeviceD3d::SetGamma` (`0x42ad35..0x42ad6b` -> `0x7d51f0`):
//! `gamma = (100 - slider) / 100.0 + 0.2`.
//!
//! Labels and fallback values are read from the selected client's FDF/image at
//! runtime; no display label or default value is copied here.

use super::*;
use pcx_play::options_defaults::Defaults;

pub(crate) const SHADOWS_MENU: &str = "ShadowsMenu";
pub(crate) const SHADOWS_KEY: &str = "unitshadows";
pub(crate) const GAMMA_SLIDER: &str = "GammaSlider";
pub(crate) const GAMMA_KEY: &str = "gamma";
/// Native `CGxDeviceD3d::SetGamma` (`0x7d3260`, `0xe7833c`) skip threshold.
pub(crate) const GAMMA_EPSILON: f32 = 2.384e-7;

pub(crate) const CONTROLS: [(&str, &str); 1] = [(SHADOWS_MENU, SHADOWS_KEY)];

pub(crate) fn supports(name: &str) -> bool {
    supports_toggle(name) || supports_scalar(name)
}

pub(crate) fn supports_toggle(name: &str) -> bool {
    CONTROLS.iter().any(|(control, _)| *control == name)
}

pub(crate) fn supports_scalar(name: &str) -> bool {
    name == GAMMA_SLIDER
}

/// Convert an authored `GammaSlider` value (`0..=100`) to the native
/// `SetDeviceGammaRamp` exponent (`0x42ad35..0x42ad6b`:
/// `(100 - slider) / 100.0 + 0.2`).
///
/// Checkpoints: `0 -> 1.20`, `20 -> 1.00`, `30 -> 0.90`, `100 -> 0.20`.
pub(crate) fn gamma_exponent(slider: f32) -> Result<f32, String> {
    if !slider.is_finite() || !(0.0..=100.0).contains(&slider) {
        return Err(format!(
            "{GAMMA_SLIDER}: value {slider} is outside the 0..=100 slider range"
        ));
    }
    Ok((100.0 - slider) / 100.0 + 0.2)
}

/// Effective gamma exponent for applied video settings. Absent applied state
/// returns `1.0` (identity) so unseeded frames are not distorted before the
/// descriptor default is loaded.
pub(crate) fn effective_gamma(settings: Option<&Settings>) -> f32 {
    settings
        .and_then(|s| s.values.get(GAMMA_SLIDER))
        .copied()
        .and_then(|slider| gamma_exponent(slider).ok())
        .unwrap_or(1.0)
}

/// Source fallback for the `gamma` descriptor (`0xe68c20`, Legacy 1.29.2.9231).
pub(crate) fn gamma_default(
    image: &[u8],
    origin: pcx_play::scripts::AssetIdentity,
) -> Result<f32, String> {
    let defaults = Defaults::discover(image, origin, crate::campaign_game_input::DISCOVERY)
        .map_err(|e| e.to_string())?;
    let raw = defaults
        .get(GAMMA_KEY)
        .ok_or_else(|| format!("{GAMMA_KEY} preference key is absent from the descriptor table"))?
        .fallback;
    parse_gamma(raw)
}

fn parse_gamma(raw: &[u8]) -> Result<f32, String> {
    if raw.is_empty() || !raw.iter().all(u8::is_ascii_digit) {
        return Err(format!("{GAMMA_KEY} fallback is not a nonnegative integer"));
    }
    let integer: u32 = std::str::from_utf8(raw)
        .map_err(|_| format!("{GAMMA_KEY} fallback is not UTF-8"))?
        .parse()
        .map_err(|_| format!("{GAMMA_KEY} fallback overflows u32"))?;
    let value = integer as f32;
    gamma_exponent(value)?;
    Ok(value)
}

/// Seed applied and draft `GammaSlider` state and attach the Bevy slider widget.
pub(crate) fn attach_gamma(
    commands: &mut Commands,
    entity: Entity,
    control: &SettingControl,
    nav: &mut Navigation,
    seed: f32,
) -> Result<(), String> {
    let Widget::Slider {
        min,
        max,
        initial,
        step,
    } = control.widget
    else {
        return Err("incompatible gamma slider control".into());
    };
    let range = Range { min, max, step };
    if !range.valid(initial) || !range.valid(seed) {
        return Err(format!("{GAMMA_SLIDER}: invalid authored slider range"));
    }
    let applied = *nav
        .applied
        .values
        .entry(control.name.clone())
        .or_insert(seed);
    let draft = *nav
        .draft
        .values
        .entry(control.name.clone())
        .or_insert(applied);
    let value = if range.valid(draft) { draft } else { applied };
    commands.entity(entity).insert((
        Slider {
            track_click: TrackClick::Snap,
            orientation: SliderOrientation::Horizontal,
        },
        SliderRange::new(min, max),
        SliderStep(step),
        SliderValue(value),
    ));
    slider::attach(commands, entity);
    Ok(())
}

fn key_for(name: &str) -> Option<&'static str> {
    CONTROLS
        .iter()
        .find(|(control, _)| *control == name)
        .map(|(_, key)| *key)
}

/// Whether the applied `unitshadows` preference enables dynamic unit/building
/// ground shadows. Absent applied state (no saved preference, no source seed
/// yet) stays enabled matching the native default (`1`); draft changes never
/// gate rendering until committed with OK.
pub(crate) fn unit_shadows_enabled(settings: Option<&Settings>) -> bool {
    settings
        .and_then(|s| s.toggles.get(SHADOWS_MENU))
        .copied()
        .unwrap_or(true)
}

/// Source fallback for the `unitshadows` descriptor: only exact `0`/`1` admitted.
#[cfg(test)]
pub(crate) fn shadows_default(
    image: &[u8],
    origin: pcx_play::scripts::AssetIdentity,
) -> Result<bool, String> {
    let defaults = Defaults::discover(image, origin, crate::campaign_game_input::DISCOVERY)
        .map_err(|e| e.to_string())?;
    let raw = defaults
        .get(SHADOWS_KEY)
        .ok_or_else(|| format!("{SHADOWS_KEY} preference key is absent from the descriptor table"))?
        .fallback;
    toggle(SHADOWS_KEY, raw)
}

/// Source fallbacks for all supported video-preference popups, read in one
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
            toggle(key, raw).map_err(|e| format!("{control}: {e}"))?,
        );
    }
    Ok(out)
}

fn toggle(key: &str, raw: &[u8]) -> Result<bool, String> {
    match raw {
        b"0" => Ok(false),
        b"1" => Ok(true),
        _ => Err(format!(
            "{key} fallback is outside the zero/one toggle profile"
        )),
    }
}

/// Resolve the authored binary `MenuItem` labels (`0` = off, `1` = on) from
/// `GlobalStrings.fdf` without hard-coding display strings.
pub(crate) fn choice_labels(choices: &[String], strings: &str) -> Result<[String; 2], String> {
    if choices.len() != 2 {
        return Err(format!(
            "{SHADOWS_MENU}: expected 2 authored choices, found {}",
            choices.len()
        ));
    }
    let resolve = |key: &str| -> Result<String, String> {
        let raw = preview::localized(strings, key)
            .map_err(|e| format!("{SHADOWS_MENU}: choice {key:?}: {e}"))?;
        let label = crate::menu_text::Label::parse(raw)
            .map_err(|e| format!("{SHADOWS_MENU}: choice {key:?}: {e}"))?;
        let visible = label.visible();
        if visible.trim().is_empty() {
            return Err(format!("{SHADOWS_MENU}: choice {key:?} is empty"));
        }
        Ok(visible)
    };
    Ok([resolve(&choices[0])?, resolve(&choices[1])?])
}

/// Seed applied and draft toggle state from the client default without
/// overwriting saved preferences or an active draft.
pub(crate) fn attach(
    control: &SettingControl,
    nav: &mut Navigation,
    seed: bool,
) -> Result<(), String> {
    if !matches!(control.widget, Widget::Popup { ref choices } if choices.len() == 2)
        || key_for(&control.name).is_none()
    {
        return Err("incompatible video-preference control".into());
    }
    let applied = *nav
        .applied
        .toggles
        .entry(control.name.clone())
        .or_insert(seed);
    nav.draft
        .toggles
        .entry(control.name.clone())
        .or_insert(applied);
    Ok(())
}

/// Select an authored `ShadowsMenu` popup row (`0` = off, `1` = on) in the draft.
pub(crate) fn select(nav: &mut Navigation, index: usize) -> Result<(), String> {
    if index > 1 {
        return Err(format!(
            "{SHADOWS_MENU}: choice index {index} is outside the authored range"
        ));
    }
    nav.draft.toggles.insert(SHADOWS_MENU.into(), index != 0);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absent_applied_state_keeps_shadows_enabled_only_explicit_false_gates() {
        assert!(unit_shadows_enabled(None));
        assert!(unit_shadows_enabled(Some(&Settings::default())));
        let mut settings = Settings::default();
        settings.toggles.insert(SHADOWS_MENU.into(), true);
        assert!(unit_shadows_enabled(Some(&settings)));
        settings.toggles.insert(SHADOWS_MENU.into(), false);
        assert!(!unit_shadows_enabled(Some(&settings)));
    }

    #[test]
    fn attach_and_select_preserve_saved_applied_state_and_draft_isolation() {
        let control = SettingControl {
            name: SHADOWS_MENU.into(),
            widget: Widget::Popup {
                choices: vec!["OFF".into(), "ON".into()],
            },
        };
        let mut nav = Navigation::default();
        attach(&control, &mut nav, false).unwrap();
        assert_eq!(nav.applied.toggles.get(SHADOWS_MENU), Some(&false));
        assert_eq!(nav.draft.toggles.get(SHADOWS_MENU), Some(&false));
        select(&mut nav, 1).unwrap();
        assert_eq!(nav.applied.toggles.get(SHADOWS_MENU), Some(&false));
        assert_eq!(nav.draft.toggles.get(SHADOWS_MENU), Some(&true));
        assert!(select(&mut nav, 2).is_err());
        // Re-attaching with a different seed never overwrites applied or draft.
        attach(&control, &mut nav, true).unwrap();
        assert_eq!(nav.applied.toggles.get(SHADOWS_MENU), Some(&false));
        assert_eq!(nav.draft.toggles.get(SHADOWS_MENU), Some(&true));
    }

    #[test]
    fn choice_labels_resolve_authored_strings_and_refuse_malformed_inputs() {
        let strings = "SYNTH_NO \"Disabled\"\nSYNTH_YES \"Enabled\"\n";
        assert_eq!(
            choice_labels(&["SYNTH_NO".into(), "SYNTH_YES".into()], strings).unwrap(),
            ["Disabled".to_string(), "Enabled".to_string()]
        );
        assert!(choice_labels(&["SYNTH_NO".into()], strings).is_err());
        assert!(choice_labels(&["SYNTH_NO".into(), "MISSING".into()], strings).is_err());
    }

    #[test]
    fn unitshadows_preference_roundtrips_through_preferences_json() {
        let mut prefs = Preferences {
            version: 1,
            settings: Settings::default(),
            audio: AudioSettings::default(),
        };
        prefs.settings.toggles.insert(SHADOWS_MENU.into(), false);
        let json = serde_json::to_string(&prefs).unwrap();
        let decoded = decode_preferences(&json).unwrap();
        assert_eq!(decoded.settings.toggles.get(SHADOWS_MENU), Some(&false));
    }

    #[test]
    fn shadows_default_refuses_non_binary_values() {
        assert!(!toggle(SHADOWS_KEY, b"0").unwrap());
        assert!(toggle(SHADOWS_KEY, b"1").unwrap());
        assert!(toggle(SHADOWS_KEY, b"2").is_err());
        assert!(toggle(SHADOWS_KEY, b"").is_err());
    }

    #[test]
    fn gamma_exponent_matches_native_linear_mapping_and_refuses_out_of_range() {
        assert!((gamma_exponent(0.0).unwrap() - 1.20).abs() < 1e-6);
        assert!((gamma_exponent(20.0).unwrap() - 1.00).abs() < 1e-6);
        assert!((gamma_exponent(30.0).unwrap() - 0.90).abs() < 1e-6);
        assert!((gamma_exponent(100.0).unwrap() - 0.20).abs() < 1e-6);
        for bad in [-1.0, 101.0, f32::NAN, f32::INFINITY] {
            assert!(gamma_exponent(bad).is_err());
        }
        assert_eq!(effective_gamma(None), 1.0);
        let mut settings = Settings::default();
        settings.values.insert(GAMMA_SLIDER.into(), 30.0);
        assert!((effective_gamma(Some(&settings)) - 0.90).abs() < 1e-6);
        assert_eq!(parse_gamma(b"30").unwrap(), 30.0);
        assert!(parse_gamma(b"101").is_err());
        assert!(parse_gamma(b"-5").is_err());
        assert!(parse_gamma(b"").is_err());
    }

    #[test]
    fn gamma_preference_roundtrips_through_preferences_json() {
        let mut prefs = Preferences {
            version: 1,
            settings: Settings::default(),
            audio: AudioSettings::default(),
        };
        prefs.settings.values.insert(GAMMA_SLIDER.into(), 45.0);
        let json = serde_json::to_string(&prefs).unwrap();
        let decoded = decode_preferences(&json).unwrap();
        assert_eq!(decoded.settings.values.get(GAMMA_SLIDER), Some(&45.0));
    }

    #[test]
    #[ignore = "requires PEACECRAFT3_INSTALL (Legacy install directory); reads Warcraft III.exe only"]
    fn legacy_image_reports_gamma_default() {
        let install = std::path::PathBuf::from(
            std::env::var_os("PEACECRAFT3_INSTALL").expect("set PEACECRAFT3_INSTALL"),
        );
        let exe = install.join("Warcraft III.exe");
        let bytes = std::fs::read(&exe).unwrap();
        let seed = gamma_default(
            &bytes,
            pcx_play::scripts::AssetIdentity {
                source: exe.display().to_string(),
                edition: "Legacy 1.29.2.9231".into(),
                version: "reviewed gamma descriptor".into(),
            },
        )
        .unwrap();
        assert_eq!(seed, 30.0);
    }

    #[test]
    #[ignore = "requires PEACECRAFT3_INSTALL (Legacy install directory); reads Warcraft III.exe only"]
    fn legacy_image_reports_unitshadows_default() {
        let install = std::path::PathBuf::from(
            std::env::var_os("PEACECRAFT3_INSTALL").expect("set PEACECRAFT3_INSTALL"),
        );
        let exe = install.join("Warcraft III.exe");
        let bytes = std::fs::read(&exe).unwrap();
        let seed = shadows_default(
            &bytes,
            pcx_play::scripts::AssetIdentity {
                source: exe.display().to_string(),
                edition: "Legacy 1.29.2.9231".into(),
                version: "reviewed unitshadows descriptor".into(),
            },
        )
        .unwrap();
        assert!(seed);
    }
}

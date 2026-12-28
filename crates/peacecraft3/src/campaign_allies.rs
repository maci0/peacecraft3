//! Alliance dialog from `UI\FrameDef\UI\AllianceDialog.fdf`: opened by the
//! upper bar's Allies button or `KEY_ALLIES` (`F11`) in networked sessions and
//! closed by Accept, Cancel or Escape.
//!
//! Legacy `Warcraft III.exe` (`0x0062e440`, `0x005ad700`) keeps the Allies
//! button disabled for local single-player sessions (`LOOP` / `NONE`), so this
//! dialog stays unreachable during single-player campaign play until a
//! networked session provider enables it. The checkbox and player-row trading
//! controls remain honestly read-only/unpopulated while no networked alliance
//! mutation backend exists.
use super::{
    Action, CampaignControlsRoot, DialogButton, Source, UpperControls, dialog_button, global,
    label, paint_backdrop,
};
use crate::{fdf::Fdf, glue_menu, menu_text};
use bevy::prelude::*;

pub(super) const FDF: &str = "UI\\FrameDef\\UI\\AllianceDialog.fdf";
const DIALOG: &str = "AllianceDialog";
const BACKDROP: &str = "AllianceBackdrop";
const TITLE: &str = "AllianceTitle";
const TRADING_TITLE: &str = "ResourceTradingTitle";
const PLAYERS_HEADER: &str = "PlayersHeader";
const HEADERS: [&str; 6] = [
    PLAYERS_HEADER,
    "AllyHeader",
    "VisionHeader",
    "UnitsHeader",
    "GoldHeader",
    "LumberHeader",
];
const ACCEPT_BUTTON: &str = "AllianceAcceptButton";
const CANCEL_BUTTON: &str = "AllianceCancelButton";
const ALLIED_VICTORY_CHECKBOX: &str = "AlliedVictoryCheckBox";
const ALLIED_VICTORY_LABEL: &str = "AlliedVictoryLabel";
const KEY: &str = "KEY_ALLIES";

pub(super) struct Art {
    pub(super) backdrop: glue_menu::Backdrop,
    pub(super) checkbox_backdrop: Option<glue_menu::Backdrop>,
    pub(super) accept: glue_menu::Button,
    pub(super) cancel: glue_menu::Button,
    pub(super) accept_material: Option<Handle<glue_menu::AdditiveImage>>,
    pub(super) cancel_material: Option<Handle<glue_menu::AdditiveImage>>,
    /// `KEY_ALLIES` from the selected `GlobalStrings.fdf`.
    pub(super) key: KeyCode,
}

impl Art {
    /// Resolves the dialog's geometry, art and strings from the parsed FDFs.
    pub(super) fn load(fdf: &mut Fdf, globals: &str) -> Result<Self, String> {
        let view = view(fdf)?;
        let (width, _) = view;
        // Measure the four TEXT frames that omit an authored Width so the
        // anchored header chain resolves inside the dialog bounds.
        for (name, span) in [
            (TITLE, width * 0.5),
            (TRADING_TITLE, width * 0.35),
            (ALLIED_VICTORY_LABEL, width * 0.4),
        ] {
            let style = menu_text::render_style(fdf, name)?;
            fdf.measure_text(name, (span, style.height));
        }
        let players_width = players_header_width(fdf, width)?;
        let players_style = menu_text::render_style(fdf, PLAYERS_HEADER)?;
        fdf.measure_text(PLAYERS_HEADER, (players_width, players_style.height));
        // The five trailing headers author Width without Height.
        for name in &HEADERS[1..] {
            let style = menu_text::render_style(fdf, name)?;
            let w = fdf.width(name).map_err(|e| e.to_string())?;
            fdf.measure_text(name, (w, style.height));
        }

        for name in [
            TITLE,
            TRADING_TITLE,
            ACCEPT_BUTTON,
            CANCEL_BUTTON,
            ALLIED_VICTORY_CHECKBOX,
            ALLIED_VICTORY_LABEL,
        ]
        .into_iter()
        .chain(HEADERS)
        {
            fdf.rect(name, view).map_err(|e| e.to_string())?;
        }
        let backdrop = glue_menu::backdrop(fdf, BACKDROP)
            .map_err(|e| e.to_string())?
            .ok_or("missing alliance dialog backdrop")?;
        let checkbox_backdrop = fdf
            .string(ALLIED_VICTORY_CHECKBOX, "ControlBackdrop")
            .and_then(|name| glue_menu::backdrop(fdf, &name).ok().flatten());
        let accept = load_button(fdf, ACCEPT_BUTTON, "accept")?;
        let cancel = load_button(fdf, CANCEL_BUTTON, "cancel")?;
        for frame in [TITLE, TRADING_TITLE, ALLIED_VICTORY_LABEL]
            .into_iter()
            .chain(HEADERS)
            .chain(accept.text.as_deref())
            .chain(cancel.text.as_deref())
        {
            let key = fdf
                .text_value(frame)
                .ok_or_else(|| format!("{frame}: missing Text"))?;
            let value = menu_text::global_string(globals, &key)
                .ok_or_else(|| format!("missing global string {key}"))?;
            menu_text::Label::parse(&value).map_err(|e| e.to_string())?;
        }
        Ok(Self {
            backdrop,
            checkbox_backdrop,
            accept,
            cancel,
            accept_material: None,
            cancel_material: None,
            key: peacecraft3::campaign_camera::authored_function_key(globals, KEY)?,
        })
    }

    /// Frames whose font the dialog draws.
    pub(super) fn font_styles(&self) -> Vec<String> {
        [TITLE, TRADING_TITLE, ALLIED_VICTORY_LABEL]
            .into_iter()
            .chain(HEADERS)
            .map(String::from)
            .chain(self.accept.text.clone())
            .chain(self.cancel.text.clone())
            .collect()
    }

    /// Every backdrop the dialog paints, for image decoding.
    pub(super) fn backdrops(&self) -> impl Iterator<Item = &glue_menu::Backdrop> {
        std::iter::once(&self.backdrop)
            .chain(self.checkbox_backdrop.as_ref())
            .chain(
                [
                    self.accept.normal.as_ref(),
                    self.accept.pushed.as_ref(),
                    self.accept.disabled.as_ref(),
                    self.cancel.normal.as_ref(),
                    self.cancel.pushed.as_ref(),
                    self.cancel.disabled.as_ref(),
                ]
                .into_iter()
                .flatten(),
            )
    }

    /// Every additive highlight the dialog buttons use.
    pub(super) fn highlights(&self) -> impl Iterator<Item = &glue_menu::Highlight> {
        self.accept
            .mouse_over
            .iter()
            .chain(self.cancel.mouse_over.iter())
    }
}

fn load_button(fdf: &Fdf, name: &str, role: &str) -> Result<glue_menu::Button, String> {
    let button = glue_menu::button(fdf, name).map_err(|e| e.to_string())?;
    if button.normal.is_none()
        || button.pushed.is_none()
        || button.disabled.is_none()
        || button.pushed_text_offset.is_none()
    {
        return Err(format!(
            "alliance {role} button lacks authored state art/offset"
        ));
    }
    if button.text.is_none() {
        return Err(format!("alliance {role} button text missing"));
    }
    Ok(button)
}

/// Derives `PlayersHeader`'s width from the symmetric left margin and the
/// authored `AllyHeader..LumberHeader` chain so the last header matches the
/// left inset inside `AllianceDialog`.
fn players_header_width(fdf: &Fdf, dialog_width: f32) -> Result<f32, String> {
    let left_margin = fdf
        .set_point(PLAYERS_HEADER)
        .map(|p| p.x)
        .filter(|x| x.is_finite() && *x >= 0.)
        .ok_or_else(|| format!("{PLAYERS_HEADER}: missing SetPoint"))?;
    let mut fixed = 0.0f32;
    for name in &HEADERS[1..] {
        let gap = fdf
            .set_point(name)
            .map(|p| p.x)
            .filter(|x| x.is_finite() && *x >= 0.)
            .ok_or_else(|| format!("{name}: missing SetPoint"))?;
        let w = fdf.width(name).map_err(|e| e.to_string())?;
        fixed += gap + w;
    }
    let width = dialog_width - 2.0 * left_margin - fixed;
    if !width.is_finite() || width <= 0.0 {
        return Err(format!("{PLAYERS_HEADER}: header chain exceeds {DIALOG}"));
    }
    Ok(width)
}

/// The live dialog entity on screen, when open.
#[derive(Default)]
pub(super) struct Shown {
    pub(super) entity: Option<Entity>,
}

fn view(fdf: &Fdf) -> Result<(f32, f32), String> {
    Ok((
        fdf.width(DIALOG).map_err(|e| e.to_string())?,
        fdf.height(DIALOG).map_err(|e| e.to_string())?,
    ))
}

fn place(rect: crate::fdf::Rect, (width, height): (f32, f32)) -> Node {
    Node {
        position_type: PositionType::Absolute,
        left: Val::Percent(rect.left / width * 100.),
        top: Val::Percent((height - rect.top()) / height * 100.),
        width: Val::Percent(rect.width / width * 100.),
        height: Val::Percent(rect.height / height * 100.),
        ..default()
    }
}

fn justify(fdf: &Fdf, frame: &str) -> Result<JustifyContent, String> {
    match fdf.string(frame, "FontJustificationH").as_deref() {
        Some("JUSTIFYLEFT") => Ok(JustifyContent::FlexStart),
        Some("JUSTIFYCENTER") => Ok(JustifyContent::Center),
        Some("JUSTIFYRIGHT") => Ok(JustifyContent::FlexEnd),
        other => Err(format!("{frame}: unsupported FontJustificationH {other:?}")),
    }
}

/// Opens or removes the Alliance dialog to match `UpperControls::allies_open`.
pub(super) fn sync(
    commands: &mut Commands,
    state: &mut UpperControls,
    images: &Assets<Image>,
    materials: &mut Assets<glue_menu::BackdropImage>,
) {
    let UpperControls {
        assets,
        allies,
        allies_open,
        last_error,
        ..
    } = state;
    let Some(source) = assets.as_mut() else {
        return;
    };
    if !*allies_open {
        if let Some(entity) = allies.entity.take() {
            commands.entity(entity).despawn();
        }
        return;
    }
    if allies.entity.is_some() {
        return;
    }
    let previous = std::mem::take(&mut source.materials);
    match dialog(commands, source, images, materials) {
        Ok(root) => {
            for handle in previous {
                materials.remove(handle.id());
            }
            allies.entity = Some(root);
        }
        Err(error) => {
            for handle in source.materials.drain(..) {
                materials.remove(handle.id());
            }
            source.materials = previous;
            *last_error = Some(error);
        }
    }
}

fn dialog(
    commands: &mut Commands,
    source: &mut Source,
    images: &Assets<Image>,
    materials: &mut Assets<glue_menu::BackdropImage>,
) -> Result<Entity, String> {
    let view = view(&source.fdf)?;
    let (width, height) = view;
    let root = commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                left: Val::Percent((1. - width / crate::mainmenu::FRAME_W) * 50.),
                top: Val::Percent((1. - height / crate::mainmenu::FRAME_H) * 50.),
                width: Val::Percent(width / crate::mainmenu::FRAME_W * 100.),
                height: Val::Percent(height / crate::mainmenu::FRAME_H * 100.),
                ..default()
            },
            Name::new(DIALOG),
            bevy::ui::GlobalZIndex(20),
            CampaignControlsRoot,
            peacecraft3::campaign_presentation::CampaignHud,
        ))
        .id();
    let backdrop = source.allies.backdrop.clone();
    paint_backdrop(
        commands,
        root,
        source,
        &backdrop,
        Vec2::new(width, height),
        images,
        materials,
    )?;

    for frame in [TITLE, TRADING_TITLE, ALLIED_VICTORY_LABEL]
        .into_iter()
        .chain(HEADERS)
    {
        let rect = source.fdf.rect(frame, view).map_err(|e| e.to_string())?;
        let mut node = place(rect, view);
        node.align_items = AlignItems::Center;
        node.justify_content = justify(&source.fdf, frame)?;
        let holder = commands
            .spawn((node, Name::new(frame), Pickable::IGNORE))
            .id();
        commands.entity(root).add_child(holder);
        let key = source
            .fdf
            .text_value(frame)
            .ok_or_else(|| format!("{frame}: missing Text"))?;
        label(commands, holder, global(source, &key)?, source, frame)?;
    }

    // AlliedVictoryCheckBox remains disabled until networked alliance mutation exists.
    let cb_rect = source
        .fdf
        .rect(ALLIED_VICTORY_CHECKBOX, view)
        .map_err(|e| e.to_string())?;
    let checkbox = commands
        .spawn((
            place(cb_rect, view),
            Name::new(ALLIED_VICTORY_CHECKBOX),
            bevy::ui::InteractionDisabled,
            Pickable::IGNORE,
        ))
        .id();
    commands.entity(root).add_child(checkbox);
    if let Some(cb_art) = source.allies.checkbox_backdrop.clone() {
        paint_backdrop(
            commands,
            checkbox,
            source,
            &cb_art,
            Vec2::new(cb_rect.width, cb_rect.height),
            images,
            materials,
        )?;
    }

    let accept = source.allies.accept.clone();
    let accept_material = source.allies.accept_material.clone();
    dialog_button(
        commands,
        source,
        root,
        DialogButton {
            frame: ACCEPT_BUTTON,
            art: accept,
            material: accept_material,
            action: Action::CloseAllies,
        },
        view,
        images,
        materials,
    )?;
    let cancel = source.allies.cancel.clone();
    let cancel_material = source.allies.cancel_material.clone();
    dialog_button(
        commands,
        source,
        root,
        DialogButton {
            frame: CANCEL_BUTTON,
            art: cancel,
            material: cancel_material,
            action: Action::CloseAllies,
        },
        view,
        images,
        materials,
    )?;
    Ok(root)
}

#[cfg(test)]
mod tests {
    use super::super::tests::{blank_backdrop, fixture_source};
    use super::*;

    const FRAMES: &str = r#"
        Frame "BACKDROP" "State" {
            BackdropBackground "Bg",
        }
        Frame "TEXT" "TitleTpl" {
            FrameFont "FixtureFont", 0.015,
            FontJustificationH JUSTIFYLEFT,
        }
        Frame "TEXT" "LabelTpl" {
            FrameFont "FixtureFont", 0.013,
            FontJustificationH JUSTIFYLEFT,
        }
        Frame "TEXT" "BtnTextTpl" {
            FrameFont "FixtureFont", 0.013,
            FontJustificationH JUSTIFYCENTER,
        }
        Frame "DIALOG" "AllianceDialog" {
            Width 0.576,
            Height 0.48,
            Frame "BACKDROP" "AllianceBackdrop" {
                SetAllPoints,
                BackdropBackground "Bg",
            }
            Frame "TEXT" "AllianceTitle" INHERITS "TitleTpl" {
                SetPoint TOPLEFT, "AllianceDialog", TOPLEFT, 0.03375, -0.03,
                Text "ALLIANCES",
            }
            Frame "TEXT" "ResourceTradingTitle" INHERITS "TitleTpl" {
                SetPoint TOPRIGHT, "AllianceDialog", TOPRIGHT, -0.045, -0.03,
                Text "RESOURCE_TRADING",
            }
            Frame "TEXT" "PlayersHeader" INHERITS "LabelTpl" {
                SetPoint TOPLEFT, "AllianceDialog", TOPLEFT, 0.03625, -0.060875,
                Text "PLAYERS",
            }
            Frame "TEXT" "AllyHeader" INHERITS "LabelTpl" {
                Width 0.0375,
                SetPoint BOTTOMLEFT, "PlayersHeader", BOTTOMRIGHT, 0.196, 0.0,
                FontJustificationH JUSTIFYCENTER,
                Text "ALLY",
            }
            Frame "TEXT" "VisionHeader" INHERITS "LabelTpl" {
                Width 0.0375,
                SetPoint BOTTOMLEFT, "AllyHeader", BOTTOMRIGHT, 0.003, 0.0,
                FontJustificationH JUSTIFYCENTER,
                Text "SHARE_VISION",
            }
            Frame "TEXT" "UnitsHeader" INHERITS "LabelTpl" {
                Width 0.0375,
                SetPoint BOTTOMLEFT, "VisionHeader", BOTTOMRIGHT, 0.003, 0.0,
                FontJustificationH JUSTIFYCENTER,
                Text "SHARE_UNITS",
            }
            Frame "TEXT" "GoldHeader" INHERITS "LabelTpl" {
                Width 0.0375,
                SetPoint BOTTOMLEFT, "UnitsHeader", BOTTOMRIGHT, 0.03625, 0.0,
                FontJustificationH JUSTIFYCENTER,
                Text "GOLD",
            }
            Frame "TEXT" "LumberHeader" INHERITS "LabelTpl" {
                Width 0.05,
                SetPoint BOTTOMLEFT, "GoldHeader", BOTTOMRIGHT, 0.01375, 0.0,
                FontJustificationH JUSTIFYCENTER,
                Text "LUMBER",
            }
            Frame "GLUETEXTBUTTON" "AllianceAcceptButton" {
                Width 0.13,
                Height 0.032,
                SetPoint BOTTOMRIGHT, "AllianceDialog", BOTTOM, -0.003, 0.03,
                ControlBackdrop "State",
                ControlPushedBackdrop "State",
                ControlDisabledBackdrop "State",
                ButtonPushedTextOffset 0.001 -0.001,
                ButtonText "AllianceAcceptButtonText",
                Frame "TEXT" "AllianceAcceptButtonText" INHERITS "BtnTextTpl" {
                    Text "ACCEPT",
                }
            }
            Frame "GLUETEXTBUTTON" "AllianceCancelButton" {
                Width 0.13,
                Height 0.032,
                SetPoint LEFT, "AllianceAcceptButton", RIGHT, 0.005, 0.0,
                ControlBackdrop "State",
                ControlPushedBackdrop "State",
                ControlDisabledBackdrop "State",
                ButtonPushedTextOffset 0.001 -0.001,
                ButtonText "AllianceCancelButtonText",
                Frame "TEXT" "AllianceCancelButtonText" INHERITS "BtnTextTpl" {
                    Text "CANCEL",
                }
            }
            Frame "GLUECHECKBOX" "AlliedVictoryCheckBox" {
                Width 0.024,
                Height 0.024,
                SetPoint BOTTOM, "AllianceDialog", BOTTOM, -0.056875, 0.06875,
                ControlBackdrop "State",
            }
            Frame "TEXT" "AlliedVictoryLabel" INHERITS "TitleTpl" {
                SetPoint LEFT, "AlliedVictoryCheckBox", RIGHT, 0.01, 0.0,
                Text "ALLIED_VICTORY",
            }
        }
    "#;

    const GLOBALS: &str = r#"StringList {
        ALLIANCES "Alliances",
        RESOURCE_TRADING "Resource Trading",
        PLAYERS "Players",
        ALLY "Ally",
        SHARE_VISION "Vision",
        SHARE_UNITS "Units",
        GOLD "Gold",
        LUMBER "Lumber",
        ACCEPT "Accept",
        CANCEL "Cancel",
        ALLIED_VICTORY "Allied Victory",
        KEY_ALLIES "Allies (|CffffffffF11|R)",
    }"#;

    #[test]
    fn load_resolves_authored_alliance_dialog_and_symmetric_header_chain() {
        let mut fdf = Fdf::parse(FRAMES).unwrap();
        let art = Art::load(&mut fdf, GLOBALS).unwrap();
        assert_eq!(art.key, KeyCode::F11);
        assert!(art.checkbox_backdrop.is_some());
        let view = (0.576, 0.48);
        let players = fdf.rect(PLAYERS_HEADER, view).unwrap();
        let lumber = fdf.rect("LumberHeader", view).unwrap();
        // Right margin of LumberHeader matches left margin of PlayersHeader.
        assert!((0.576 - (lumber.left + lumber.width) - players.left).abs() < 1e-5);
        assert!(Art::load(&mut fdf, "StringList {}").is_err());
    }

    #[test]
    fn sync_spawns_and_despawns_alliance_dialog() {
        let mut fdf = Fdf::parse(FRAMES).unwrap();
        let art = Art::load(&mut fdf, GLOBALS).unwrap();
        let mut source = fixture_source(fdf);
        source.globals = GLOBALS.into();
        source.allies = Art {
            backdrop: blank_backdrop(),
            checkbox_backdrop: None,
            accept: glue_menu::Button {
                normal: Some(blank_backdrop()),
                pushed: Some(blank_backdrop()),
                disabled: Some(blank_backdrop()),
                mouse_over: None,
                text: art.accept.text,
                pushed_text_offset: Some([0.001, -0.001]),
                shortcut: None,
            },
            cancel: glue_menu::Button {
                normal: Some(blank_backdrop()),
                pushed: Some(blank_backdrop()),
                disabled: Some(blank_backdrop()),
                mouse_over: None,
                text: art.cancel.text,
                pushed_text_offset: Some([0.001, -0.001]),
                shortcut: None,
            },
            accept_material: None,
            cancel_material: None,
            key: KeyCode::F11,
        };
        let mut world = World::new();
        let mut state = UpperControls {
            assets: Some(source),
            allies_open: true,
            ..default()
        };
        let mut materials = Assets::default();
        let images = Assets::default();
        let mut run = |world: &mut World, state: &mut UpperControls| {
            let mut queue = bevy::ecs::world::CommandQueue::default();
            sync(
                &mut Commands::new(&mut queue, world),
                state,
                &images,
                &mut materials,
            );
            queue.apply(world);
        };
        run(&mut world, &mut state);
        let entity = state.allies.entity.unwrap();
        assert_eq!(world.get::<Name>(entity).unwrap().as_str(), DIALOG);
        assert!(state.last_error.is_none());
        state.allies_open = false;
        run(&mut world, &mut state);
        assert!(state.allies.entity.is_none());
        assert!(world.get_entity(entity).is_err());
    }
}

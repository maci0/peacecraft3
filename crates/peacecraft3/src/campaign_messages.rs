//! Executed timed text on the published campaign UI camera.
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use pcx_objects::editor::messages::MessageStyle;
use pcx_play::{map_startup_host::MapStartupHost, playercolor_host::TimedMessage};
use peacecraft3::{
    browser_configuration::SelectedMapSources,
    campaign_camera::{CampaignCamera, CampaignCameraSet},
    campaign_presentation::{CampaignHud, CampaignPresentationSet},
    map_binding::{AssetReceipt, receipt},
    map_requests::MapRequests,
    map_script_session::MapScriptSession,
};
use std::sync::Weak;

#[path = "campaign_dialogue.rs"]
mod dialogue;

#[derive(Resource, Default)]
pub(crate) struct CampaignMessages {
    session: Option<Weak<()>>,
    root: Option<Entity>,
    /// Transmission panel, its portrait slot, and the start time of the scene it shows.
    scene: Option<(Entity, Option<Entity>, f64)>,
    dialogue: Option<dialogue::DialogueAssets>,
    dialogue_attempted: bool,
    font: Option<Handle<Font>>,
    font_policy: Option<std::sync::Arc<pcx_play::font_pair_policy::PairPolicy>>,
    style: Option<MessageStyle>,
    attempted: bool,
    visible: Vec<u64>,
    pub receipts: Vec<AssetReceipt>,
    pub last_error: Option<String>,
}
/// Text shown to the local player this session, oldest first, for the message log
/// dialog. Sampled once per frame from the live messages, so a message that
/// starts and expires between two frames (zero duration) is not recorded.
#[derive(Resource, Default)]
pub(crate) struct MessageHistory {
    session: Option<Weak<()>>,
    /// Highest `TimedMessage::sequence` already recorded.
    recorded: u64,
    lines: std::collections::VecDeque<pcx_script::ScriptString>,
    /// Entry cap, bound by the log dialog from its `TextAreaMaxLines`.
    limit: Option<usize>,
    revision: u64,
}
impl MessageHistory {
    pub(crate) fn lines(&self) -> Result<Vec<&str>, String> {
        self.lines
            .iter()
            .map(|line| {
                line.as_utf8()
                    .map_err(|e| format!("message history is not UTF-8: {e}"))
            })
            .collect()
    }
    /// Changes whenever `lines` does.
    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }
    pub(crate) fn limit_to(&mut self, limit: usize) {
        if self.limit != Some(limit) {
            self.limit = Some(limit);
            self.trim();
        }
    }
    fn trim(&mut self) {
        let Some(limit) = self.limit else {
            return;
        };
        if self.lines.len() > limit {
            self.lines.drain(..self.lines.len() - limit);
            self.revision += 1;
        }
    }
    pub(crate) fn absorb<'a>(&mut self, visible: impl IntoIterator<Item = &'a TimedMessage>) {
        let mut added = false;
        for entry in visible {
            if entry.sequence > self.recorded {
                self.recorded = entry.sequence;
                self.lines.push_back(entry.text.clone());
                added = true;
            }
        }
        if added {
            self.revision += 1;
            self.trim();
        }
    }
}
fn record_history(
    mut session: ResMut<MapScriptSession<MapStartupHost>>,
    mut history: ResMut<MessageHistory>,
) {
    let witness = session.session_witness();
    if !match (&history.session, &witness) {
        (Some(a), Some(b)) => Weak::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    } {
        let limit = history.limit;
        *history = MessageHistory {
            session: witness,
            limit,
            revision: history.revision + 1,
            ..default()
        };
    }
    let Some(objects) = session.host().map(|host| host.objects()) else {
        return;
    };
    let (Some(messages), Some(now)) = (objects.messages(), objects.timer_game_time()) else {
        return;
    };
    history.absorb(messages.visible(now));
}
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct CampaignMessagesSet;

pub(crate) fn install(app: &mut App) {
    app.init_resource::<CampaignMessages>()
        .init_resource::<MessageHistory>()
        .add_systems(
            Update,
            (
                record_history,
                project
                    .in_set(CampaignMessagesSet)
                    .after(CampaignCameraSet)
                    .before(CampaignPresentationSet),
            ),
        );
}
fn remove_root(commands: &mut Commands, state: &mut CampaignMessages) {
    if let Some(root) = state.root.take() {
        commands.entity(root).despawn();
    }
    state.visible.clear();
}
fn remove_scene(commands: &mut Commands, state: &mut CampaignMessages) {
    if let Some((root, _, _)) = state.scene.take() {
        commands.entity(root).despawn();
    }
}
impl CampaignMessages {
    pub(crate) fn transmission_portrait_slot(&self) -> Option<Entity> {
        self.scene.and_then(|(_, slot, _)| slot)
    }
}
#[derive(SystemParam)]
struct MessageAssets<'w, 's> {
    fonts: ResMut<'w, Assets<Font>>,
    images: ResMut<'w, Assets<Image>>,
    materials: ResMut<'w, Assets<crate::glue_menu::BackdropImage>>,
    nodes: Query<'w, 's, &'static mut Node>,
    preferences: Option<Res<'w, crate::menu_screens::Navigation>>,
    launcher: Option<Res<'w, crate::launch_gui::Launcher>>,
}
fn set_active(node: &mut Node, active: bool) {
    node.display = if active { Display::Flex } else { Display::None };
}
/// Native `SetCinematicScene` (`0x5f3290..0x5f3357`) only checks
/// `ForceCinematicSubtitles` and `opt[0x22]` (`subtitles`) on its
/// non-cinematic branch; when cinematic mode hides the ordinary interface
/// (`interface_visible == Some(false)`), speaker and dialogue render
/// unconditionally.
fn resolve_scene_show_text(
    interface_visible: Option<bool>,
    force_override: Option<bool>,
    applied: Option<&crate::menu_screens::Settings>,
    launcher: Option<&crate::launch_gui::Launcher>,
) -> Result<bool, String> {
    if interface_visible == Some(false) {
        return Ok(true);
    }
    resolve_show_subtitles(force_override, applied, launcher)
}

fn resolve_show_subtitles(
    force_override: Option<bool>,
    applied: Option<&crate::menu_screens::Settings>,
    launcher: Option<&crate::launch_gui::Launcher>,
) -> Result<bool, String> {
    crate::menu_settings::sound_preference::effective_subtitles(force_override, applied, || {
        let install = launcher.and_then(crate::launch_gui::selected_install);
        crate::menu_lighting::with_client_image(install.as_deref(), |source, image| {
            crate::menu_settings::sound_preference::subtitles_default(
                image,
                pcx_play::scripts::AssetIdentity {
                    source: source.into(),
                    edition: "selected menu client".into(),
                    version: "reviewed Legacy 1.29.2.9231 subtitles profile".into(),
                },
            )
        })
    })
}

fn project(
    mut commands: Commands,
    mut session: ResMut<MapScriptSession<MapStartupHost>>,
    view: Res<CampaignCamera>,
    sources: Res<SelectedMapSources>,
    requests: Res<MapRequests>,
    assets: MessageAssets,
    mut state: ResMut<CampaignMessages>,
) {
    let MessageAssets {
        mut fonts,
        mut images,
        mut materials,
        mut nodes,
        preferences,
        launcher,
    } = assets;
    let witness = session.session_witness();
    if !match (&state.session, &witness) {
        (Some(a), Some(b)) => Weak::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    } {
        remove_root(&mut commands, &mut state);
        remove_scene(&mut commands, &mut state);
        if let Some(dialogue) = state.dialogue.take() {
            dialogue.release(&mut images, &mut fonts, &mut materials);
        }
        if let Some(font) = state.font.take() {
            fonts.remove(font.id());
        }
        *state = CampaignMessages {
            session: witness,
            ..default()
        };
    }
    let active = view.active();
    for root in state
        .root
        .into_iter()
        .chain(state.scene.map(|(root, _, _)| root))
    {
        if let Ok(mut node) = nodes.get_mut(root) {
            set_active(&mut node, active);
        }
    }
    if !active {
        return;
    }
    // A scene shows until it ends or its scene duration elapses.
    let scene = session.host().and_then(|h| {
        let objects = h.objects();
        let now = objects.timer_game_time()?;
        objects
            .cinematic_scene()
            .filter(|s| now < s.started + f64::from(s.scene_duration))
            .cloned()
    });
    if state.scene.map(|(_, _, at)| at) != scene.as_ref().map(|s| s.started) {
        remove_scene(&mut commands, &mut state);
        if let Some(dialogue) = state.dialogue.as_mut() {
            dialogue.clear_materials(&mut materials);
        }
    }
    let pending_scene = scene.filter(|_| state.scene.is_none());
    let Some(entries) = session.host().and_then(|h| {
        let objects = h.objects();
        let entries: Vec<_> = objects
            .messages()
            .zip(objects.timer_game_time())
            .map(|(messages, now)| messages.visible(now).collect())
            .unwrap_or_default();
        let visible: Vec<_> = entries.iter().map(|entry| entry.sequence).collect();
        (visible != state.visible || pending_scene.is_some())
            .then(|| entries.into_iter().cloned().collect::<Vec<_>>())
    }) else {
        return;
    };
    let visible: Vec<u64> = entries.iter().map(|entry| entry.sequence).collect();
    if entries.is_empty() {
        remove_root(&mut commands, &mut state);
        if pending_scene.is_none() {
            return;
        }
    }
    let (Some(context), Some(bindings)) = (session.context(), requests.bindings.as_ref()) else {
        return;
    };
    if !requests
        .admission
        .shared_context()
        .as_ref()
        .is_some_and(|selected| std::sync::Arc::ptr_eq(selected, context))
        || !requests
            .published_receipts
            .as_ref()
            .is_some_and(|published| std::sync::Arc::ptr_eq(published, &bindings.receipts))
    {
        return;
    }
    let Some(reader) = sources.for_receipts(&bindings.receipts) else {
        return;
    };
    if let Some(scene) = &pending_scene {
        if !state.dialogue_attempted {
            let race = session.host().and_then(|host| {
                host.objects()
                    .local_race_preference_constant()
                    .ok()
                    .flatten()
            });
            state.dialogue_attempted = true;
            let result = race
                .as_deref()
                .and_then(|race| race.strip_prefix("RACE_PREF_"))
                .ok_or_else(|| "transmission has no local race preference".to_string())
                .and_then(|race| {
                    dialogue::DialogueAssets::load(&reader, race, &mut images, &mut fonts)
                });
            match result {
                Ok(dialogue) => {
                    state.receipts.extend(dialogue.receipts.clone());
                    if !dialogue.unsupported.is_empty() {
                        state.last_error = Some(dialogue.unsupported.join("; "));
                    }
                    state.dialogue = Some(dialogue);
                }
                Err(error) => state.last_error = Some(error),
            }
        }
        if state.dialogue.is_some() {
            let presentation = session
                .host()
                .and_then(|host| host.objects().presentation());
            let interface_visible = presentation.and_then(|p| p.interface_visible);
            let force_override = presentation.and_then(|p| p.cinematic_subtitles);
            let show_text = match resolve_scene_show_text(
                interface_visible,
                force_override,
                preferences.as_deref().map(|nav| &nav.applied),
                launcher.as_deref(),
            ) {
                Ok(show) => show,
                Err(error) => {
                    state.last_error = Some(error);
                    false
                }
            };
            let dialogue = state.dialogue.as_mut().expect("checked dialogue");
            match dialogue.paint(&mut commands, scene, &images, &mut materials, show_text) {
                Ok((root, slot)) => state.scene = Some((root, slot, scene.started)),
                Err(error) => state.last_error = Some(error),
            }
        }
    }
    if entries.is_empty() {
        return;
    }
    if state.font.is_none() {
        if state.attempted {
            return;
        }
        state.attempted = true;
        let result = (|| {
            let misc = reader
                .resolve_bounded("UI\\MiscUI.txt", 1 << 20)
                .map_err(|e| e.to_string())?;
            let skin = reader
                .resolve_bounded("UI\\war3skins.txt", 1 << 20)
                .map_err(|e| e.to_string())?;
            let style = MessageStyle::read(&misc.bytes, &skin.bytes, 1 << 20)?;
            let font = reader
                .resolve_bounded(&style.font_path, 16 << 20)
                .map_err(|e| format!("{}: {e}", style.font_path))?;
            if !crate::hud_render::font_registers(&font.bytes) {
                return Err(format!("{}: font has no readable face", style.font_path));
            }
            Ok((
                style,
                Font::from_bytes(font.bytes.clone()),
                vec![receipt(&misc), receipt(&skin), receipt(&font)],
            ))
        })();
        match result {
            Ok((style, font, receipts)) => {
                state.font = Some(fonts.add(font));
                let install = launcher
                    .as_deref()
                    .and_then(crate::launch_gui::selected_install);
                state.font_policy =
                    crate::menu_lighting::with_client_image(install.as_deref(), |label, image| {
                        pcx_play::font_pair_policy::PairPolicy::read(
                            image,
                            pcx_play::campaign_inputs::client_identity(image, label),
                        )
                        .map(std::sync::Arc::new)
                    })
                    .ok();
                state.style = Some(style);
                state.receipts.extend(receipts);
            }
            Err(error) => {
                state.last_error = Some(error);
                return;
            }
        }
    }
    if visible == state.visible {
        return;
    }
    let Some(layout) = session
        .host()
        .and_then(|host| host.objects().message_layout())
        .cloned()
    else {
        state.last_error =
            Some("message frame geometry was not admitted with this map session".into());
        return;
    };
    let result = entries
        .last()
        .ok_or_else(|| "no live messages".to_string())
        .and_then(|entry| {
            let [x, y] = entry.position;
            layout.placement(x, y)
        })
        .and_then(|placement| {
            paint_with_font(
                &mut commands,
                &entries,
                state.style.as_ref().expect("loaded style"),
                state.font.as_ref().expect("loaded font"),
                placement,
                state.font_policy.as_ref(),
                u32::from(layout.unit_font_flags()),
            )
        });
    match result {
        Ok(root) => {
            remove_root(&mut commands, &mut state);
            state.root = Some(root);
            state.visible = visible;
            if !state.dialogue_attempted
                || state
                    .dialogue
                    .as_ref()
                    .is_some_and(|dialogue| dialogue.unsupported.is_empty())
            {
                state.last_error = None;
            }
        }
        Err(error) => {
            remove_root(&mut commands, &mut state);
            state.visible = visible;
            state.last_error = Some(error);
        }
    }
}
#[cfg(test)]
pub(crate) fn paint(
    commands: &mut Commands,
    entries: &[TimedMessage],
    style: &MessageStyle,
    font: &Handle<Font>,
    placement: pcx_play::message_layout::Placement,
) -> Result<Entity, String> {
    paint_with_font(commands, entries, style, font, placement, None, 0)
}

fn paint_with_font(
    commands: &mut Commands,
    entries: &[TimedMessage],
    style: &MessageStyle,
    font: &Handle<Font>,
    placement: pcx_play::message_layout::Placement,
    font_policy: Option<&std::sync::Arc<pcx_play::font_pair_policy::PairPolicy>>,
    font_flags: u32,
) -> Result<Entity, String> {
    let height_vh = style.height / crate::mainmenu::FRAME_H * 100.;
    if !height_vh.is_finite() || height_vh <= 0.0 {
        return Err("message font height is unrepresentable".into());
    }
    let [viewport_x, viewport_y] = placement.viewport;
    // `CMessageFrame` (`0x88b9b6..0x88bb56`) holds `trunc(frame_h / line_h)` slots from
    // the top and leaves the fractional remainder below the bottom-most (newest) line.
    let max_lines = (placement.height / style.height).floor();
    let (bottom_frame, height_frame) = if max_lines >= 1.0 && max_lines.is_finite() {
        let used = max_lines * style.height;
        (placement.bottom + (placement.height - used).max(0.), used)
    } else {
        (placement.bottom, placement.height)
    };
    let [left, bottom, width, height] = [
        placement.left / viewport_x * 100.,
        bottom_frame / viewport_y * 100.,
        placement.width / viewport_x * 100.,
        height_frame / viewport_y * 100.,
    ];
    if viewport_x <= 0.
        || viewport_y <= 0.
        || [left, bottom, width, height].iter().any(|v| !v.is_finite())
    {
        return Err("message placement is unrepresentable".into());
    }
    let parsed = entries
        .iter()
        .map(|entry| {
            // Map string tables store line breaks as CR LF; one break, not two.
            let text = entry
                .text
                .as_utf8()
                .map_err(|e| format!("message text is not UTF-8: {e}"))?;
            crate::rich_text::parse(&text.replace("\r\n", "\n")).map_err(|e| e.to_string())
        })
        .collect::<Result<Vec<_>, _>>()?;
    if parsed.iter().any(|text| !text.unsupported.is_empty()) {
        return Err("message contains unsupported text substitutions".into());
    }
    let root = commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                left: percent(left),
                bottom: percent(bottom),
                width: percent(width),
                max_height: percent(height),
                flex_direction: FlexDirection::Column,
                justify_content: JustifyContent::FlexEnd,
                overflow: Overflow::clip(),
                ..default()
            },
            CampaignHud,
            Pickable::IGNORE,
            Name::new("Campaign text messages"),
        ))
        .id();
    for text in parsed {
        let text_font = TextFont {
            font: bevy::text::FontSource::Handle(font.clone()),
            font_size: bevy::text::FontSize::Vh(height_vh),
            ..default()
        };
        let shadow_colour = {
            let [b, g, r, a] = placement.shadow_colour.to_le_bytes();
            Color::linear_rgba(
                f32::from(r) / 255.,
                f32::from(g) / 255.,
                f32::from(b) / 255.,
                f32::from(a) / 255.,
            )
        };
        let line = commands
            .spawn((
                Text::new(""),
                text_font.clone(),
                TextColor(Color::WHITE),
                TextLayout::new(
                    bevy::text::Justify::Left,
                    bevy::text::LineBreak::WordBoundary,
                ),
                TextShadow {
                    offset: Vec2::ZERO,
                    color: shadow_colour,
                },
                crate::glue_menu::FrameShadow(Vec2::from(placement.shadow_offset)),
                // The authored height is the line pitch, as for the other HUD fonts.
                bevy::text::FontHinting::Disabled,
                bevy::text::LineHeight::RelativeToFont(1.0),
                Pickable::IGNORE,
            ))
            .id();
        if let Some(policy) = font_policy {
            commands
                .entity(line)
                .insert(crate::hud_render::source_font_with_flags(
                    policy,
                    style.height / crate::mainmenu::FRAME_H,
                    font_flags,
                ));
        }
        for span in text.spans {
            let color = span
                .colour
                .map(|c| Color::linear_rgba(c[0], c[1], c[2], c[3]))
                .unwrap_or(Color::WHITE);
            let child = commands
                .spawn((
                    TextSpan::new(span.text),
                    text_font.clone(),
                    TextColor(color),
                    bevy::text::LineHeight::RelativeToFont(1.0),
                    Pickable::IGNORE,
                ))
                .id();
            commands.entity(line).add_child(child);
        }
        commands.entity(root).add_child(line);
    }
    Ok(root)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;
    #[test]
    fn campaign_nodes_hide_and_restore_without_erasing_layout() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins);
        let parent = app
            .world_mut()
            .spawn((
                Node {
                    left: percent(23.),
                    ..default()
                },
                CampaignHud,
            ))
            .id();
        let child = app
            .world_mut()
            .spawn((Node::default(), Visibility::Visible))
            .id();
        app.world_mut().entity_mut(parent).add_child(child);
        app.world_mut()
            .run_system_once(|mut nodes: Query<&mut Node, With<CampaignHud>>| {
                let mut node = nodes.single_mut().unwrap();
                set_active(&mut node, false);
            })
            .unwrap();
        assert_eq!(
            app.world().get::<Node>(parent).unwrap().display,
            Display::None
        );
        assert_eq!(
            *app.world().get::<Visibility>(child).unwrap(),
            Visibility::Visible
        );
        app.world_mut()
            .run_system_once(|mut nodes: Query<&mut Node, With<CampaignHud>>| {
                set_active(&mut nodes.single_mut().unwrap(), true);
            })
            .unwrap();
        let node = app.world().get::<Node>(parent).unwrap();
        assert_eq!(node.display, Display::Flex);
        assert_eq!(node.left, percent(23.));
    }
    #[test]
    fn message_text_preserves_authored_colours_and_scales_with_the_view() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins);
        app.world_mut()
            .run_system_once(|mut commands: Commands| {
                paint(
                    &mut commands,
                    &[TimedMessage {
                        sequence: 1,
                        position: [0., 0.],
                        text: "a|c7f123456b|r|nc".into(),
                        started_at: 0.,
                        expires_at: 4.,
                    }],
                    &MessageStyle {
                        font_path: "synthetic.ttf".into(),
                        height: 0.03,
                    },
                    &Handle::default(),
                    pcx_play::message_layout::Placement {
                        left: 0.051875,
                        bottom: 0.2305,
                        width: 0.5,
                        height: 0.25,
                        viewport: [0.8, 0.6],
                        shadow_offset: [0.001, -0.001],
                        shadow_colour: 0xff00_0000,
                    },
                )
                .unwrap();
            })
            .unwrap();
        app.world_mut()
            .run_system_once(|mut commands: Commands| {
                assert!(
                    paint(
                        &mut commands,
                        &[TimedMessage {
                            sequence: 2,
                            position: [0., 0.],
                            text: "x".into(),
                            started_at: 0.,
                            expires_at: 1.
                        }],
                        &MessageStyle {
                            font_path: "synthetic.ttf".into(),
                            height: f32::MAX
                        },
                        &Handle::default(),
                        pcx_play::message_layout::Placement {
                            left: 0.051875,
                            bottom: 0.2305,
                            width: 0.5,
                            height: 0.25,
                            viewport: [0.8, 0.6],
                            shadow_offset: [0.001, -0.001],
                            shadow_colour: 0xff00_0000,
                        },
                    )
                    .is_err()
                );
                assert!(
                    paint(
                        &mut commands,
                        &[TimedMessage {
                            sequence: 3,
                            position: [0., 0.],
                            text: "x".into(),
                            started_at: 0.,
                            expires_at: 1.
                        }],
                        &MessageStyle {
                            font_path: "synthetic.ttf".into(),
                            height: 0.03
                        },
                        &Handle::default(),
                        pcx_play::message_layout::Placement {
                            left: 0.051875,
                            bottom: 0.2305,
                            width: 0.5,
                            height: 0.25,
                            viewport: [0., 0.6],
                            shadow_offset: [0.001, -0.001],
                            shadow_colour: 0xff00_0000,
                        },
                    )
                    .is_err()
                );
            })
            .unwrap();
        let world = app.world_mut();
        let mut roots = world.query_filtered::<&Node, With<CampaignHud>>();
        let root = roots.single(world).unwrap();
        let Val::Percent(left) = root.left else {
            panic!("relative message placement");
        };
        assert!((left - 6.484375).abs() < 0.00001);
        let Val::Percent(bottom) = root.bottom else {
            panic!("relative message placement");
        };
        // `0.25 / 0.03` fits 8 full lines (`0.24`), leaving `0.01` below the newest line.
        assert!((bottom - (0.2305_f32 + 0.01) / 0.6 * 100.).abs() < 0.0001);
        let Val::Percent(width) = root.width else {
            panic!("relative message width");
        };
        assert!((width - 62.5).abs() < 0.00001);
        let Val::Percent(max_height) = root.max_height else {
            panic!("relative message height");
        };
        assert!((max_height - 0.24_f32 / 0.6 * 100.).abs() < 0.0001);
        let mut spans = world.query::<(&TextSpan, &TextColor, &TextFont)>();
        let spans: Vec<_> = spans.iter(world).collect();
        assert_eq!(spans.len(), 3);
        assert_eq!(spans[1].0.0, "b");
        assert_eq!(
            spans[1].1.0,
            Color::linear_rgba(18. / 255., 52. / 255., 86. / 255., 127. / 255.)
        );
        let bevy::text::FontSize::Vh(size) = spans[0].2.font_size else {
            panic!("relative font size");
        };
        assert!((size - 5.).abs() < 0.00001);
    }
    #[cfg(all(feature = "test-fixtures", not(target_arch = "wasm32")))]
    fn show_synthetic_component_message(host: &mut MapStartupHost, position: [f32; 2], text: &str) {
        use pcx_script::{Host, Value};
        let objects = host.objects_mut();
        let local = objects
            .native("GetLocalPlayer", &[])
            .expect("synthetic component message requires a local player");
        objects
            .native(
                "DisplayTimedTextToPlayer",
                &[
                    local,
                    Value::Real(position[0]),
                    Value::Real(position[1]),
                    Value::Real(3600.),
                    Value::Str(text.into()),
                ],
            )
            .expect("synthetic component message must be admitted");
    }
    /// Component test for host-bound layout admission. The timed text is injected
    /// through each published host's own natives; it is not mission evidence.
    #[cfg(all(feature = "test-fixtures", not(target_arch = "wasm32")))]
    #[test]
    #[ignore = "requires PCX_NATIVE_CHAPTER_* selecting an admitted local chapter map"]
    fn launcher_changes_and_lookalike_sessions_cannot_rebind_message_layout() {
        let mut app = crate::native_campaign::tests::started_app();
        {
            let mut session = app
                .world_mut()
                .resource_mut::<MapScriptSession<MapStartupHost>>();
            let host = session.host().expect("published first host");
            show_synthetic_component_message(host, [0.25, 0.4], "synthetic component A");
        }
        let camera = app.world_mut().spawn_empty().id();
        app.insert_resource(CampaignCamera::active_for_test(camera))
            .init_resource::<Assets<Font>>()
            .init_resource::<Assets<Image>>()
            .init_resource::<Assets<crate::glue_menu::BackdropImage>>();
        install(&mut app);
        for _ in 0..6 {
            app.update();
        }
        let (root, left) = {
            let state = app.world().resource::<CampaignMessages>();
            assert!(
                state.last_error.is_none(),
                "messages: {:?}",
                state.last_error
            );
            let root = state
                .root
                .expect("synthetic component message must display");
            let node = app.world().get::<Node>(root).unwrap();
            let Val::Percent(left) = node.left else {
                panic!("relative message placement");
            };
            (root, left)
        };
        let expansion = std::env::var("PCX_NATIVE_CHAPTER_ADDON").as_deref() == Ok("tft");
        app.insert_resource(crate::launch_gui::Launcher::test_source(
            "/pcx-missing-client".to_string(),
            expansion,
        ));
        for _ in 0..3 {
            app.update();
        }
        {
            let state = app.world().resource::<CampaignMessages>();
            assert!(
                state.last_error.is_none(),
                "launcher change: {:?}",
                state.last_error
            );
            assert_eq!(state.root, Some(root));
            let node = app.world().get::<Node>(root).unwrap();
            assert_eq!(node.left, percent(left));
        }
        let mut next = crate::native_campaign::tests::started_app();
        let mut replacement = next
            .world_mut()
            .remove_resource::<MapScriptSession<MapStartupHost>>()
            .unwrap();
        {
            let host = replacement.host().expect("published second host");
            show_synthetic_component_message(host, [0.75, 0.9], "synthetic component B");
        }
        let next_requests = next.world_mut().remove_resource::<MapRequests>().unwrap();
        let next_sources = next
            .world_mut()
            .remove_resource::<SelectedMapSources>()
            .unwrap();
        let old_context = app
            .world()
            .resource::<MapRequests>()
            .admission
            .shared_context()
            .unwrap();
        assert!(!std::sync::Arc::ptr_eq(
            &old_context,
            replacement.context().unwrap()
        ));
        app.insert_resource(replacement);
        app.update();
        assert!(app.world().get_entity(root).is_err());
        assert!(
            app.world().resource::<CampaignMessages>().root.is_none(),
            "a lookalike session cannot reuse the previous layout"
        );
        let expected = {
            let mut session = app
                .world_mut()
                .resource_mut::<MapScriptSession<MapStartupHost>>();
            let objects = session.host().unwrap().objects();
            let now = objects
                .timer_game_time()
                .expect("selected map has game time");
            let message = objects
                .messages()
                .expect("admitted messages")
                .visible(now)
                .last()
                .expect("synthetic replacement message");
            assert_eq!(message.text, "synthetic component B");
            let position = message.position;
            let layout = objects.message_layout().expect("admitted message layout");
            let placement = layout.placement(position[0], position[1]).unwrap();
            (
                percent(placement.left / placement.viewport[0] * 100.),
                percent(placement.bottom / placement.viewport[1] * 100.),
            )
        };
        app.insert_resource(next_requests)
            .insert_resource(next_sources);
        for _ in 0..6 {
            app.update();
        }
        let state = app.world().resource::<CampaignMessages>();
        assert!(
            state.last_error.is_none(),
            "replacement messages: {:?}",
            state.last_error
        );
        let new_root = state
            .root
            .expect("replacement session must mount its own messages");
        assert_ne!(new_root, root);
        let node = app.world().get::<Node>(new_root).unwrap();
        assert_eq!(node.left, expected.0);
        assert_eq!(node.bottom, expected.1);
    }
    fn timed(sequence: u64, text: &str) -> TimedMessage {
        TimedMessage {
            sequence,
            position: [0., 0.],
            text: text.into(),
            started_at: 0.,
            expires_at: 1.,
        }
    }
    #[test]
    fn history_keeps_invalid_bytes_until_checked_projection_and_recovers_after_trim() {
        let mut history = MessageHistory::default();
        history.limit_to(1);
        let mut entry = timed(1, "");
        entry.text = vec![0xc3, 0xff].into();
        history.absorb([&entry]);
        assert_eq!(history.lines[0].as_bytes(), &[0xc3, 0xff]);
        assert!(history.lines().unwrap_err().contains("UTF-8"));
        history.absorb([&timed(2, "recovered")]);
        assert_eq!(history.lines().unwrap(), ["recovered"]);
    }
    #[test]
    fn history_records_each_live_message_once_in_order_within_its_limit() {
        let mut history = MessageHistory::default();
        history.limit_to(3);
        let revision = history.revision();
        history.absorb([&timed(2, "a"), &timed(3, "b")]);
        history.absorb([&timed(3, "b"), &timed(5, "c")]);
        assert_eq!(history.lines().unwrap(), ["a", "b", "c"]);
        let revision_after_three = history.revision();
        assert!(revision_after_three > revision);
        history.absorb([&timed(5, "c")]);
        assert_eq!(history.revision(), revision_after_three);
        history.absorb([&timed(6, "d")]);
        assert_eq!(history.lines().unwrap(), ["b", "c", "d"]);
        history.limit_to(1);
        assert_eq!(history.lines().unwrap(), ["d"]);
    }

    #[test]
    fn message_stack_places_newest_at_bottom_above_line_remainder() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins);
        let root = app
            .world_mut()
            .run_system_once(|mut commands: Commands| {
                paint(
                    &mut commands,
                    &[timed(1, " "), timed(2, "MAIN QUEST")],
                    &MessageStyle {
                        font_path: "synthetic.ttf".into(),
                        height: 0.015,
                    },
                    &Handle::default(),
                    pcx_play::message_layout::Placement {
                        left: 0.051875,
                        bottom: 0.2305,
                        width: 0.5,
                        height: 0.25,
                        viewport: [0.8, 0.6],
                        shadow_offset: [0.001, -0.001],
                        shadow_colour: 0xff00_0000,
                    },
                )
                .unwrap()
            })
            .unwrap();
        let node = app.world().get::<Node>(root).unwrap();
        assert_eq!(node.flex_direction, FlexDirection::Column);
        assert_eq!(node.justify_content, JustifyContent::FlexEnd);
        let expected_bottom = (0.2305 + (0.25 - 16.0 * 0.015)) / 0.6 * 100.;
        let expected_height = (16.0 * 0.015) / 0.6 * 100.;
        let Val::Percent(actual_bottom) = node.bottom else {
            panic!("expected percent bottom");
        };
        let Val::Percent(actual_height) = node.max_height else {
            panic!("expected percent max_height");
        };
        assert!((actual_bottom - expected_bottom).abs() < 1e-4);
        assert!((actual_height - expected_height).abs() < 1e-4);
    }
}

#[cfg(test)]
mod crlf_tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;

    /// Map `.wts` strings carry CR LF; the text must hold one break per line.
    #[test]
    fn crlf_in_message_text_is_one_line_break() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins);
        app.world_mut()
            .run_system_once(|mut commands: Commands| {
                paint(
                    &mut commands,
                    &[TimedMessage {
                        sequence: 1,
                        position: [0., 0.],
                        text: "one\r\ntwo".into(),
                        started_at: 0.,
                        expires_at: 4.,
                    }],
                    &MessageStyle {
                        font_path: "synthetic.ttf".into(),
                        height: 0.03,
                    },
                    &Handle::default(),
                    pcx_play::message_layout::Placement {
                        left: 0.05,
                        bottom: 0.2,
                        width: 0.5,
                        height: 0.25,
                        viewport: [0.8, 0.6],
                        shadow_offset: [0.001, -0.001],
                        shadow_colour: 0xff00_0000,
                    },
                )
                .unwrap();
            })
            .unwrap();
        let world = app.world_mut();
        let text: String = world
            .query::<&TextSpan>()
            .iter(world)
            .map(|span| span.0.as_str())
            .collect();
        assert_eq!(text, "one\ntwo");
        // The authored height is the line pitch, on the line and on every span.
        let pitches: Vec<_> = world
            .query_filtered::<&bevy::text::LineHeight, Or<(With<Text>, With<TextSpan>)>>()
            .iter(world)
            .copied()
            .collect();
        assert!(!pitches.is_empty());
        assert!(
            pitches
                .iter()
                .all(|p| *p == bevy::text::LineHeight::RelativeToFont(1.0)),
            "{pitches:?}"
        );
    }

    #[test]
    fn resolve_show_subtitles_gates_on_force_and_applied_without_inventing_default() {
        use crate::menu_settings::sound_preference::SUBTITLES_TOGGLE;
        let mut nav = crate::menu_screens::Navigation::default();
        // Draft true with applied false must not enable subtitles.
        nav.applied.toggles.insert(SUBTITLES_TOGGLE.into(), false);
        nav.draft.toggles.insert(SUBTITLES_TOGGLE.into(), true);
        assert_eq!(
            resolve_show_subtitles(None, Some(&nav.applied), None),
            Ok(false)
        );
        assert_eq!(
            resolve_show_subtitles(Some(false), Some(&nav.applied), None),
            Ok(false)
        );
        // ForceCinematicSubtitles(true) wins over applied false.
        assert_eq!(
            resolve_show_subtitles(Some(true), Some(&nav.applied), None),
            Ok(true)
        );
        // Applied true enables subtitles without needing a client image.
        nav.applied.toggles.insert(SUBTITLES_TOGGLE.into(), true);
        assert_eq!(
            resolve_show_subtitles(None, Some(&nav.applied), None),
            Ok(true)
        );
        // Absent applied preference without a client image returns an error instead of a guess.
        assert!(resolve_show_subtitles(None, None, None).is_err());
    }

    #[test]
    fn cinematic_mode_shows_scene_text_regardless_of_subtitles_preference() {
        use crate::menu_settings::sound_preference::SUBTITLES_TOGGLE;
        let mut nav = crate::menu_screens::Navigation::default();
        nav.applied.toggles.insert(SUBTITLES_TOGGLE.into(), false);
        // Outside cinematic mode, subtitles=false hides scene text.
        assert_eq!(
            resolve_scene_show_text(Some(true), None, Some(&nav.applied), None),
            Ok(false)
        );
        assert_eq!(
            resolve_scene_show_text(None, None, Some(&nav.applied), None),
            Ok(false)
        );
        // Inside cinematic mode (interface_visible == Some(false)), speaker and
        // dialogue render unconditionally even with subtitles=false and no ForceCinematicSubtitles.
        assert_eq!(
            resolve_scene_show_text(Some(false), None, Some(&nav.applied), None),
            Ok(true)
        );
        assert_eq!(
            resolve_scene_show_text(Some(false), Some(false), None, None),
            Ok(true)
        );
    }
}

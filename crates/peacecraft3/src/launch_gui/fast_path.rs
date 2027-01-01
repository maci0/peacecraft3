//! Draws the settled launcher without running the app's schedules.
//!
//! Once every launcher animation has settled and no input is pending, only the
//! clock changes between frames. Such a frame advances time and diagnostics,
//! then composites the baked interface layers, the logo sheen and the sky in one
//! draw. `launcher_fast_composite.wesl` must match `launcher_sky.wesl` and
//! `launcher_logo.wesl`, since both paths alternate on screen.
//!
//! Input, window events and animation return to full updates on the same frame.
//! A full update also runs every [`FULL_UPDATE_INTERVAL`], so asset loads,
//! background jobs and the search for an install keep progressing.

use super::{
    Launcher, LauncherPanel, MenuLayer, ambience,
    plate::{self, ForgeMaterial, Hanging},
};
use bevy::{
    app::Main,
    asset::AssetId,
    diagnostic::{DiagnosticMeasurement, DiagnosticsStore, FrameCount, FrameTimeDiagnosticsPlugin},
    ecs::{message::Messages, schedule::ScheduleLabel},
    input::{
        keyboard::{KeyboardFocusLost, KeyboardInput},
        mouse::{MouseButtonInput, MouseMotion, MouseWheel},
        touch::TouchInput,
    },
    picking::pointer::PointerInput,
    prelude::*,
    render::{
        Render, RenderApp, RenderFastPath, RenderSystems,
        camera::{ExtractedCamera, SortedCameras},
        render_asset::RenderAssets,
        render_phase::{DrawFunctions, PhaseItem, ViewSortedRenderPhases},
        render_resource::{
            AddressMode, BindGroupEntry, BindGroupId, BindGroupLayoutEntry, BindingResource,
            BindingType, BufferBindingType, BufferDescriptor, BufferId, BufferUsages,
            ColorTargetState, ColorWrites, CommandEncoderDescriptor, Extent3d, FilterMode,
            IndexFormat, LoadOp, MultisampleState, Operations, PipelineCache,
            PipelineCompilationOptions, PipelineLayoutDescriptor, PrimitiveState, RawFragmentState,
            RawRenderPipelineDescriptor, RawVertexState, RenderBundle, RenderBundleDescriptor,
            RenderBundleEncoderDescriptor, RenderPassColorAttachment, RenderPassDescriptor,
            RenderPipeline, Sampler, SamplerBindingType, SamplerDescriptor, ShaderModuleDescriptor,
            ShaderSource, ShaderStages, SpecializedRenderPipelines, StoreOp, SurfaceTexture,
            Texture, TextureDescriptor, TextureDimension, TextureFormat, TextureSampleType,
            TextureUsages, TextureView, TextureViewDescriptor, TextureViewDimension, WgpuColor,
        },
        renderer::{RenderDevice, RenderQueue},
        sync_world::MainEntity,
        texture::GpuImage,
        view::{ExtractedView, SurfaceData, ViewUniformOffset},
    },
    time::{TimeReceiver, TimeSender, TimeUpdateStrategy},
    ui::CalculatedClip,
    ui_render::{
        BoxShadowSamples, DrawUi, DrawUiMaterial, ExtractedUiMaterialNodes, ImageNodeBindGroups,
        PreparedUiMaterial, TransparentUi, UiAntiAlias, UiBatch, UiCameraView, UiMaterialBatch,
        UiMaterialMeta, UiMaterialPipeline, UiMeta, UiPipeline, UiPipelineKey,
        box_shadow::{
            BoxShadowMeta, BoxShadowPipeline, BoxShadowPipelineKey, DrawBoxShadows, UiShadowsBatch,
        },
        prelude::UiMaterialKey,
    },
    window::{
        CursorEntered, CursorLeft, CursorMoved, FileDragAndDrop, Ime, PresentMode, PrimaryWindow,
        WindowBackendScaleFactorChanged, WindowCloseRequested, WindowDestroyed, WindowFocused,
        WindowMoved, WindowOccluded, WindowResized, WindowScaleFactorChanged, WindowThemeChanged,
    },
};
use std::time::Duration;

/// Longest time between full updates while settled.
const FULL_UPDATE_INTERVAL: Duration = Duration::from_millis(250);

#[derive(ScheduleLabel, Clone, Debug, PartialEq, Eq, Hash)]
struct LauncherMain;

#[derive(Clone, Copy, Default)]
struct SkyLogoSnapshot {
    sky_image: Option<AssetId<Image>>,
    sky_settings: Vec4,
    sky_look: Vec4,
    logo_image: Option<AssetId<Image>>,
    logo_settings: Vec4,
}

#[derive(Resource, Default)]
struct LauncherFastState {
    settled_frames: u32,
    fast_frame_active: bool,
    /// Whether the render world could draw the last extracted frame by itself.
    bundle_ready: bool,
    last_full_update: Option<bevy::platform::time::Instant>,
    primary_window: Option<Entity>,
    window_size: (u32, u32),
    present_mode: Option<PresentMode>,
    sky_logo: SkyLogoSnapshot,
}

struct CompositePipelineState {
    format: TextureFormat,
    layout: bevy::render::render_resource::BindGroupLayout,
    pipeline: RenderPipeline,
    sampler: Sampler,
    params_buffer: bevy::render::render_resource::Buffer,
}

struct CachedLayerTextures {
    size: (u32, u32),
    format: TextureFormat,
    _below_tex: Texture,
    below_view: TextureView,
    _above_tex: Texture,
    above_view: TextureView,
}

#[derive(Clone, Copy, Default)]
struct CompositeStaticMeta {
    art_size: Vec2,
    has_above: bool,
    has_logo: bool,
    logo_rect: Vec4,
    logo_clip: Vec4,
}

#[derive(Resource, Default)]
struct FastRenderCache {
    main_settled: bool,
    run_fast_this_frame: bool,
    pending_time: f32,
    primary_render_window: Option<Entity>,
    window_size: (u32, u32),
    present_mode: Option<PresentMode>,
    target_format: Option<TextureFormat>,
    sky_logo: SkyLogoSnapshot,
    static_meta: CompositeStaticMeta,
    composite: Option<CompositePipelineState>,
    layers: Option<CachedLayerTextures>,
    bundle: Option<RenderBundle>,
}

pub(super) struct LauncherFastPathPlugin;

impl Plugin for LauncherFastPathPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<LauncherFastState>();
        app.add_systems(LauncherMain, run_main_or_fast);
    }

    fn finish(&self, app: &mut App) {
        // Only activate when a real RenderApp exists (skip headless unit tests).
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        render_app
            .init_resource::<FastRenderCache>()
            .insert_resource(RenderFastPath {
                try_extract: try_fast_extract,
                render: fast_render,
            })
            .add_systems(
                Render,
                record_fast_bundle
                    .in_set(RenderSystems::Render)
                    .after(bevy::render::renderer::render_system),
            );
        if app.main().update_schedule == Some(Main.intern()) {
            app.main_mut().update_schedule = Some(LauncherMain.intern());
        }
    }
}

fn messages_empty<T: Message>(world: &World) -> bool {
    world
        .get_resource::<Messages<T>>()
        .is_none_or(Messages::is_empty)
}

fn no_pending_events(world: &World) -> bool {
    messages_empty::<KeyboardInput>(world)
        && messages_empty::<KeyboardFocusLost>(world)
        && messages_empty::<MouseButtonInput>(world)
        && messages_empty::<MouseMotion>(world)
        && messages_empty::<MouseWheel>(world)
        && messages_empty::<TouchInput>(world)
        && messages_empty::<CursorMoved>(world)
        && messages_empty::<CursorEntered>(world)
        && messages_empty::<CursorLeft>(world)
        && messages_empty::<WindowResized>(world)
        && messages_empty::<WindowMoved>(world)
        && messages_empty::<WindowCloseRequested>(world)
        && messages_empty::<WindowDestroyed>(world)
        && messages_empty::<WindowFocused>(world)
        && messages_empty::<WindowOccluded>(world)
        && messages_empty::<WindowScaleFactorChanged>(world)
        && messages_empty::<WindowBackendScaleFactorChanged>(world)
        && messages_empty::<WindowThemeChanged>(world)
        && messages_empty::<FileDragAndDrop>(world)
        && messages_empty::<Ime>(world)
        && messages_empty::<AppExit>(world)
        && messages_empty::<PointerInput>(world)
        && world
            .get_resource::<ButtonInput<KeyCode>>()
            .is_none_or(|b| b.get_pressed().next().is_none())
        && world
            .get_resource::<ButtonInput<MouseButton>>()
            .is_none_or(|b| b.get_pressed().next().is_none())
        && world
            .get_resource::<crate::button_actions::ButtonActions>()
            .is_none_or(|a| a.entities.is_empty())
}

/// Takes one timestamp, as `time_system` does, so that the channel keeps the
/// one that pipelined rendering leaves buffered.
fn take_frame_instant(world: &World) -> bevy::platform::time::Instant {
    world
        .get_resource::<TimeReceiver>()
        .and_then(|receiver| receiver.0.try_recv().ok())
        .unwrap_or_else(bevy::platform::time::Instant::now)
}

fn is_automatic_time(world: &World) -> bool {
    matches!(
        world.get_resource::<TimeUpdateStrategy>(),
        None | Some(TimeUpdateStrategy::Automatic)
    )
}

fn primary_window_info_slow(world: &mut World) -> Option<(Entity, (u32, u32), PresentMode)> {
    let mut q = world.query_filtered::<(Entity, &Window), With<PrimaryWindow>>();
    let (entity, w) = q.single(world).ok()?;
    let size = (w.physical_width(), w.physical_height());
    if size.0 == 0 || size.1 == 0 {
        return None;
    }
    Some((entity, size, w.present_mode))
}

fn snapshot_sky_logo(world: &mut World) -> SkyLogoSnapshot {
    let mut snap = SkyLogoSnapshot::default();
    let sky_handle = world
        .query::<&MaterialNode<ambience::SkyMaterial>>()
        .iter(world)
        .next()
        .map(|m| m.0.id());
    if let Some(id) = sky_handle
        && let Some(mats) = world.get_resource::<Assets<ambience::SkyMaterial>>()
        && let Some(mat) = mats.get(id)
    {
        snap.sky_image = Some(mat.landscape.id());
        snap.sky_settings = mat.settings;
        snap.sky_look = mat.look;
    }
    let logo_handle = world
        .query::<&MaterialNode<ambience::LogoMaterial>>()
        .iter(world)
        .next()
        .map(|m| m.0.id());
    if let Some(id) = logo_handle
        && let Some(mats) = world.get_resource::<Assets<ambience::LogoMaterial>>()
        && let Some(mat) = mats.get(id)
    {
        snap.logo_image = Some(mat.logo.id());
        snap.logo_settings = mat.settings;
    }
    snap
}

fn launcher_is_settled(world: &mut World) -> bool {
    if !is_automatic_time(world) || !no_pending_events(world) {
        return false;
    }
    if world
        .get_resource::<crate::intro::Intro>()
        .is_some_and(crate::intro::Intro::playing)
    {
        return false;
    }
    if world
        .get_resource::<peacecraft3::campaign_camera::CampaignCamera>()
        .is_some_and(|c| c.active())
    {
        return false;
    }
    if world.get_resource::<Launcher>().is_some_and(|l| l.staging) {
        return false;
    }
    // Only a full update collects a newly chosen edition's chapters and music.
    if world
        .get_resource::<crate::native_campaign::Chapters>()
        .is_some_and(crate::native_campaign::Chapters::is_reading)
    {
        return false;
    }
    if !world
        .get_resource::<ambience::AmbienceSettled>()
        .is_some_and(|s| s.0)
    {
        return false;
    }
    if !world
        .get_resource::<ambience::LookSettled>()
        .is_some_and(|s| s.0)
    {
        return false;
    }
    if !world
        .get_resource::<plate::PlateSettled>()
        .is_some_and(|s| s.0)
    {
        return false;
    }
    if world
        .get_resource::<pcx_gfx::performance::DebugOverlay>()
        .is_some_and(|d| d.visible)
    {
        return false;
    }
    if world
        .query_filtered::<Entity, With<bevy::render::view::screenshot::Screenshot>>()
        .iter(world)
        .next()
        .is_some()
    {
        return false;
    }
    if world
        .query_filtered::<Entity, With<MenuLayer>>()
        .iter(world)
        .next()
        .is_some()
    {
        return false;
    }
    let panel_visible = world
        .query_filtered::<&Visibility, With<LauncherPanel>>()
        .iter(world)
        .any(|v| *v == Visibility::Visible);
    if !panel_visible {
        return false;
    }
    let motion = world
        .get_resource::<ambience::Motion>()
        .is_some_and(|m| m.0);
    world.query::<&Hanging>().iter(world).all(|h| match h {
        Hanging::Falling { age, .. } => !motion || *age >= plate::DROP_SECONDS,
        Hanging::Rising { .. } => false,
    })
}

/// Whether this frame can skip the Main schedule. Runs every frame, so it only looks up resources.
fn can_run_fast(world: &World) -> bool {
    let Some(state) = world.get_resource::<LauncherFastState>() else {
        return false;
    };
    if state.settled_frames < 2 || !state.bundle_ready {
        return false;
    }
    let Some(win_entity) = state.primary_window else {
        return false;
    };
    let Some(w) = world.get::<Window>(win_entity) else {
        return false;
    };
    let size = (w.physical_width(), w.physical_height());
    if size != state.window_size || Some(w.present_mode) != state.present_mode {
        return false;
    }
    if !is_automatic_time(world) || !no_pending_events(world) {
        return false;
    }

    let now = bevy::platform::time::Instant::now();
    if state
        .last_full_update
        .is_none_or(|last| now.saturating_duration_since(last) >= FULL_UPDATE_INTERVAL)
    {
        return false;
    }
    let est_delta = world
        .get_resource::<Time<Real>>()
        .and_then(|t| t.last_update())
        .map_or(Duration::ZERO, |prev| now.saturating_duration_since(prev));

    !pcx_gfx::performance::overlay_needs_full_update(world, est_delta)
}

fn run_main_or_fast(world: &mut World) {
    if can_run_fast(world) {
        let now = take_frame_instant(world);
        let delta = {
            let mut real = world.resource_mut::<Time<Real>>();
            real.update_with_instant(now);
            real.delta()
        };
        {
            let mut virt = world.resource_mut::<Time<Virtual>>();
            virt.advance_by(delta);
            let generic = virt.as_generic();
            *world.resource_mut::<Time>() = generic;
        }
        let frame_count = if let Some(mut fc) = world.get_resource_mut::<FrameCount>() {
            fc.0 = fc.0.wrapping_add(1);
            fc.0
        } else {
            0
        };
        let delta_secs = delta.as_secs_f64();
        if let Some(mut store) = world.get_resource_mut::<DiagnosticsStore>() {
            if let Some(diag) = store.get_mut(&FrameTimeDiagnosticsPlugin::FRAME_COUNT) {
                diag.add_measurement(DiagnosticMeasurement {
                    time: now,
                    value: frame_count as f64,
                });
            }
            if delta_secs > 0.0 {
                if let Some(diag) = store.get_mut(&FrameTimeDiagnosticsPlugin::FRAME_TIME) {
                    diag.add_measurement(DiagnosticMeasurement {
                        time: now,
                        value: delta_secs * 1000.0,
                    });
                }
                if let Some(diag) = store.get_mut(&FrameTimeDiagnosticsPlugin::FPS) {
                    diag.add_measurement(DiagnosticMeasurement {
                        time: now,
                        value: 1.0 / delta_secs,
                    });
                }
            }
        }
        pcx_gfx::performance::record_fast_frame_sample(world, delta);
        world.resource_mut::<LauncherFastState>().fast_frame_active = true;
        return;
    }

    {
        let mut state = world.resource_mut::<LauncherFastState>();
        state.fast_frame_active = false;
        state.last_full_update = Some(bevy::platform::time::Instant::now());
    }
    world.run_schedule(Main);

    let settled = launcher_is_settled(world);
    let win_info = primary_window_info_slow(world);
    let sky_logo = if settled {
        snapshot_sky_logo(world)
    } else {
        SkyLogoSnapshot::default()
    };
    let mut state = world.resource_mut::<LauncherFastState>();
    if settled && let Some((entity, size, present)) = win_info {
        state.primary_window = Some(entity);
        state.sky_logo = sky_logo;
        if state.window_size == size && state.present_mode == Some(present) {
            state.settled_frames = state.settled_frames.saturating_add(1);
        } else {
            state.window_size = size;
            state.present_mode = Some(present);
            state.settled_frames = 1;
        }
    } else {
        state.settled_frames = 0;
    }
}

fn try_fast_extract(main_world: &mut World, render_world: &mut World) -> bool {
    let Some(mut state) = main_world.get_resource_mut::<LauncherFastState>() else {
        return false;
    };
    let fast_active = state.fast_frame_active;
    let main_settled = state.settled_frames >= 1;
    let main_window_size = state.window_size;
    let main_present_mode = state.present_mode;
    let sky_logo = state.sky_logo;

    let Some(mut cache) = render_world.get_resource_mut::<FastRenderCache>() else {
        return false;
    };
    cache.main_settled = main_settled;
    cache.sky_logo = sky_logo;

    state.bundle_ready = cache.bundle.is_some()
        && cache.window_size == main_window_size
        && cache.present_mode == main_present_mode;
    if !fast_active || !state.bundle_ready {
        cache.run_fast_this_frame = false;
        return false;
    }

    let time = main_world.resource::<Time>();
    cache.pending_time = time.elapsed_secs_wrapped();
    cache.run_fast_this_frame = true;
    true
}

fn smoothstep01(x: f32) -> f32 {
    let c = x.clamp(0.0, 1.0);
    c * c * (3.0 - 2.0 * c)
}

fn wgsl_fract(x: f32) -> f32 {
    x - x.floor()
}

fn wgsl_hash(px: f32, py: f32) -> f32 {
    let mut qx = wgsl_fract(px * 0.1031);
    let mut qy = wgsl_fract(py * 0.1030);
    let d = qx * (qy + 33.33) + qy * (qx + 33.33);
    qx += d;
    qy += d;
    wgsl_fract((qx + qy) * qx)
}

fn wgsl_noise(px: f32, py: f32) -> f32 {
    let cx = px.floor();
    let cy = py.floor();
    let fx = px - cx;
    let fy = py - cy;
    let sx = fx * fx * (3.0 - 2.0 * fx);
    let sy = fy * fy * (3.0 - 2.0 * fy);
    let a = wgsl_hash(cx, cy);
    let b = wgsl_hash(cx + 1.0, cy);
    let c = wgsl_hash(cx, cy + 1.0);
    let d = wgsl_hash(cx + 1.0, cy + 1.0);
    let m0 = a + (b - a) * sx;
    let m1 = c + (d - c) * sx;
    m0 + (m1 - m0) * sy
}

fn build_composite_frame_bytes(
    elapsed: f32,
    window_size: (u32, u32),
    sky_logo: &SkyLogoSnapshot,
    meta: &CompositeStaticMeta,
) -> [u8; 11 * 16] {
    const KEEP_HEIGHT: f32 = 0.094;
    const SWEEP_SECONDS: f32 = 7.0;

    let size = Vec2::new(window_size.0 as f32, window_size.1 as f32);
    let art = meta.art_size.max(Vec2::ONE);
    let t = elapsed * sky_logo.sky_settings.w;
    let frost = smoothstep01(sky_logo.sky_settings.x);
    let aspect = size.x / size.y.max(1.0);
    let art_aspect = art.x / art.y;

    let zoom = 1.07 + 0.03 * (t * 0.06).sin();
    let cover = (size.x / art.x).max(size.y / art.y) * zoom;
    let visible = size / (art * cover);
    let focus = Vec2::new(
        0.70 + 0.16 * (t * 0.043).sin(),
        0.34 + 0.14 * (t * 0.031).sin(),
    ) + sky_logo.sky_look.truncate().truncate() * 0.13;
    let p_origin = (Vec2::ONE - visible) * focus;
    let texel = 1.4 / (art.y * cover * KEEP_HEIGHT);
    let post_scale = (1.0 - 0.7 * sky_logo.sky_settings.y) * smoothstep01(sky_logo.sky_settings.z);

    let sunlit = Vec3::new(0.34, 0.11, 0.025).lerp(Vec3::new(0.07, 0.13, 0.24), frost) * 0.45;
    let wall = Vec3::new(0.020, 0.013, 0.011).lerp(Vec3::new(0.010, 0.017, 0.031), frost);
    let burning = 0.75 + 0.25 * wgsl_noise(t * 5.0, 4.0);
    let beacon_burning =
        Vec3::new(1.0, 0.44, 0.10).lerp(Vec3::new(0.30, 0.68, 1.0), frost) * burning;
    let pulse = 0.9 + 0.1 * (t * 0.5).sin();
    let sunlight_pulse = Vec3::new(1.0, 0.42, 0.10).lerp(Vec3::new(0.42, 0.72, 1.0), frost) * pulse;
    let mist_colour = Vec3::new(0.30, 0.13, 0.05).lerp(Vec3::new(0.10, 0.19, 0.30), frost) * 0.7;

    let screen_offset = sky_logo.sky_look.truncate().truncate() * 0.03;
    let logo_sweep = wgsl_fract(elapsed / SWEEP_SECONDS) * 4.5 - 0.3;

    let vecs = [
        Vec4::new(
            t,
            frost,
            f32::from(u8::from(meta.has_above)),
            f32::from(u8::from(meta.has_logo)),
        ),
        Vec4::new(p_origin.x, p_origin.y, visible.x, visible.y),
        Vec4::new(aspect, art_aspect, texel, post_scale),
        Vec4::new(
            screen_offset.x,
            screen_offset.y,
            logo_sweep,
            sky_logo.logo_settings.x,
        ),
        Vec4::new(sunlit.x, sunlit.y, sunlit.z, sky_logo.logo_settings.y),
        Vec4::new(wall.x, wall.y, wall.z, 0.0),
        Vec4::new(beacon_burning.x, beacon_burning.y, beacon_burning.z, 0.0),
        Vec4::new(sunlight_pulse.x, sunlight_pulse.y, sunlight_pulse.z, 0.0),
        Vec4::new(mist_colour.x, mist_colour.y, mist_colour.z, 0.0),
        meta.logo_rect,
        meta.logo_clip,
    ];
    let mut bytes = [0u8; 11 * 16];
    for (i, v) in vecs.iter().enumerate() {
        for (j, f) in v.to_array().iter().enumerate() {
            let off = (i * 4 + j) * 4;
            bytes[off..off + 4].copy_from_slice(&f.to_le_bytes());
        }
    }
    bytes
}

fn fast_render(render_world: &mut World) {
    draw_composite(render_world);
    // The next full update expects a timestamp, as every ordinary frame sends one.
    if let Some(sender) = render_world.get_resource::<TimeSender>() {
        let _ = sender.0.try_send(bevy::platform::time::Instant::now());
    }
}

fn draw_composite(render_world: &mut World) {
    let (render_win, expected_format, frame_bytes) = {
        let Some(mut cache) = render_world.get_resource_mut::<FastRenderCache>() else {
            return;
        };
        if !cache.run_fast_this_frame || cache.bundle.is_none() || cache.composite.is_none() {
            cache.run_fast_this_frame = false;
            return;
        }
        cache.run_fast_this_frame = false;
        let (Some(win), Some(fmt)) = (cache.primary_render_window, cache.target_format) else {
            cache.bundle = None;
            return;
        };
        let bytes = build_composite_frame_bytes(
            cache.pending_time,
            cache.window_size,
            &cache.sky_logo,
            &cache.static_meta,
        );
        (win, fmt, bytes)
    };

    let mut invalidate = false;
    {
        let render_device = render_world.resource::<RenderDevice>();
        let render_queue = render_world.resource::<RenderQueue>();
        let cache = render_world.resource::<FastRenderCache>();
        let (Some(comp), Some(bundle)) = (cache.composite.as_ref(), cache.bundle.as_ref()) else {
            return;
        };

        render_queue.write_buffer(&comp.params_buffer, 0, &frame_bytes);

        let acquired = render_world
            .get::<SurfaceData>(render_win)
            .and_then(SurfaceData::acquire_fast_frame);

        if let Some((surface_texture, texture_view, view_format)) = acquired {
            if view_format != expected_format {
                drop(surface_texture);
                invalidate = true;
            } else {
                let mut encoder = render_device.create_command_encoder(&CommandEncoderDescriptor {
                    label: Some("launcher_fast_encoder"),
                });
                {
                    let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                        label: Some("launcher_fast_pass"),
                        color_attachments: &[Some(RenderPassColorAttachment {
                            view: &texture_view,
                            depth_slice: None,
                            resolve_target: None,
                            ops: Operations {
                                load: LoadOp::Clear(WgpuColor::BLACK),
                                store: StoreOp::Store,
                            },
                        })],
                        depth_stencil_attachment: None,
                        timestamp_writes: None,
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });
                    pass.execute_bundles(std::iter::once(bundle));
                }
                render_queue.submit([encoder.finish()]);
                SurfaceTexture::from(surface_texture).present(render_queue);
            }
        } else {
            invalidate = true;
        }
    }

    if invalidate {
        render_world.resource_mut::<FastRenderCache>().bundle = None;
    }
}

fn ensure_composite_pipeline(
    cache: &mut FastRenderCache,
    render_device: &RenderDevice,
    surface_format: TextureFormat,
) {
    if cache
        .composite
        .as_ref()
        .is_some_and(|c| c.format == surface_format)
    {
        return;
    }
    let device = render_device.wgpu_device();
    let module = device.create_shader_module(ShaderModuleDescriptor {
        label: Some("launcher_fast_composite_shader"),
        source: ShaderSource::Wgsl(include_str!("launcher_fast_composite.wesl").into()),
    });
    let layout = render_device.create_bind_group_layout(
        Some("launcher_fast_composite_layout"),
        &[
            BindGroupLayoutEntry {
                binding: 0,
                visibility: ShaderStages::FRAGMENT,
                ty: BindingType::Buffer {
                    ty: BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            BindGroupLayoutEntry {
                binding: 1,
                visibility: ShaderStages::FRAGMENT,
                ty: BindingType::Texture {
                    sample_type: TextureSampleType::Float { filterable: true },
                    view_dimension: TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            BindGroupLayoutEntry {
                binding: 2,
                visibility: ShaderStages::FRAGMENT,
                ty: BindingType::Sampler(SamplerBindingType::Filtering),
                count: None,
            },
            BindGroupLayoutEntry {
                binding: 3,
                visibility: ShaderStages::FRAGMENT,
                ty: BindingType::Texture {
                    sample_type: TextureSampleType::Float { filterable: true },
                    view_dimension: TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            BindGroupLayoutEntry {
                binding: 4,
                visibility: ShaderStages::FRAGMENT,
                ty: BindingType::Texture {
                    sample_type: TextureSampleType::Float { filterable: true },
                    view_dimension: TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            BindGroupLayoutEntry {
                binding: 5,
                visibility: ShaderStages::FRAGMENT,
                ty: BindingType::Texture {
                    sample_type: TextureSampleType::Float { filterable: true },
                    view_dimension: TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
        ],
    );
    let pipeline_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
        label: Some("launcher_fast_composite_pipeline_layout"),
        bind_group_layouts: &[Some(&*layout)],
        immediate_size: 0,
    });
    let raw_pipeline = device.create_render_pipeline(&RawRenderPipelineDescriptor {
        label: Some("launcher_fast_composite_pipeline"),
        layout: Some(&pipeline_layout),
        vertex: RawVertexState {
            module: &module,
            entry_point: Some("vertex"),
            compilation_options: PipelineCompilationOptions::default(),
            buffers: &[],
        },
        primitive: PrimitiveState::default(),
        depth_stencil: None,
        multisample: MultisampleState::default(),
        fragment: Some(RawFragmentState {
            module: &module,
            entry_point: Some("fragment"),
            compilation_options: PipelineCompilationOptions::default(),
            targets: &[Some(ColorTargetState {
                format: surface_format,
                blend: None,
                write_mask: ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    });
    let sampler = render_device.create_sampler(&SamplerDescriptor {
        label: Some("launcher_fast_linear_sampler"),
        address_mode_u: AddressMode::ClampToEdge,
        address_mode_v: AddressMode::ClampToEdge,
        mag_filter: FilterMode::Linear,
        min_filter: FilterMode::Linear,
        ..default()
    });
    let params_buffer = render_device.create_buffer(&BufferDescriptor {
        label: Some("launcher_fast_composite_params"),
        size: 11 * 16,
        usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    cache.composite = Some(CompositePipelineState {
        format: surface_format,
        layout,
        pipeline: RenderPipeline::from(raw_pipeline),
        sampler,
        params_buffer,
    });
}

fn ensure_layer_textures(
    cache: &mut FastRenderCache,
    render_device: &RenderDevice,
    size: (u32, u32),
    format: TextureFormat,
) {
    if cache
        .layers
        .as_ref()
        .is_some_and(|l| l.size == size && l.format == format)
    {
        return;
    }
    let make = |label| {
        let tex = render_device.create_texture(&TextureDescriptor {
            label: Some(label),
            size: Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format,
            usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = tex.create_view(&TextureViewDescriptor::default());
        (tex, view)
    };
    let (below_tex, below_view) = make("launcher_fast_below");
    let (above_tex, above_view) = make("launcher_fast_above");
    cache.layers = Some(CachedLayerTextures {
        size,
        format,
        _below_tex: below_tex,
        below_view,
        _above_tex: above_tex,
        above_view,
    });
}

fn record_fast_bundle(world: &mut World) {
    let main_settled = world
        .get_resource::<FastRenderCache>()
        .is_some_and(|c| c.main_settled);
    if !main_settled {
        if let Some(mut cache) = world.get_resource_mut::<FastRenderCache>() {
            cache.bundle = None;
        }
        return;
    }

    let primary_info = {
        let mut q = world.query_filtered::<(
            Entity,
            &MainEntity,
            &bevy::render::view::ExtractedWindow,
            &SurfaceData,
        ), With<PrimaryWindow>>();
        q.single(world).ok().map(|(render_entity, me, win, surf)| {
            (
                render_entity,
                *me,
                (win.physical_width, win.physical_height),
                win.present_mode,
                surf.surface_view_format(),
            )
        })
    };
    let Some((render_win, primary_main_entity, window_size, present_mode, surface_format)) =
        primary_info
    else {
        world.resource_mut::<FastRenderCache>().bundle = None;
        return;
    };

    let Some((bundle, static_meta)) =
        build_composite_bundle(world, primary_main_entity, window_size, surface_format)
    else {
        world.resource_mut::<FastRenderCache>().bundle = None;
        return;
    };
    let mut cache = world.resource_mut::<FastRenderCache>();
    cache.primary_render_window = Some(render_win);
    cache.window_size = window_size;
    cache.present_mode = Some(present_mode);
    cache.target_format = Some(surface_format);
    cache.static_meta = static_meta;
    cache.bundle = Some(bundle);
}

/// Extracts logo screen rect and axis-aligned clip rect in physical pixels.
/// Returns `Ok(None)` if no logo is visible or it is fully clipped; returns `Err(())`
/// if the logo has non-axis-aligned transform/clip (fall back to normal path).
fn extract_logo_bounds(world: &World, window_size: (u32, u32)) -> Result<Option<(Vec4, Vec4)>, ()> {
    let extracted_logos = world
        .get_resource::<ExtractedUiMaterialNodes<ambience::LogoMaterial>>()
        .ok_or(())?;
    let mut found = None;
    for (_, subnodes) in extracted_logos.uinodes.values() {
        for node in subnodes.values() {
            if found.is_some() {
                return Err(());
            }
            found = Some(node);
        }
    }
    let Some(node) = found else {
        return Ok(None);
    };
    let m = node.transform.matrix2;
    if m.x_axis.y.abs() > 1e-4 || m.y_axis.x.abs() > 1e-4 {
        return Err(());
    }
    let half = node.rect.size() * 0.5;
    let p0 = node.transform.transform_point2(-half);
    let p1 = node.transform.transform_point2(half);
    let min = p0.min(p1);
    let max = p0.max(p1);
    let extent = max - min;
    if extent.x <= 0.0 || extent.y <= 0.0 {
        return Ok(None);
    }
    let logo_rect = Vec4::new(min.x, min.y, 1.0 / extent.x, 1.0 / extent.y);

    let mut clip_min = Vec2::ZERO;
    let mut clip_max = Vec2::new(window_size.0 as f32, window_size.1 as f32);
    if let Some(clip) = &node.clip {
        match clip {
            CalculatedClip::FullyClipped => return Ok(None),
            CalculatedClip::Rects(rects) => {
                for r in rects {
                    let inv = r.world_to_clip_local.inverse();
                    let im = inv.matrix2;
                    if im.x_axis.y.abs() > 1e-4 || im.y_axis.x.abs() > 1e-4 {
                        return Err(());
                    }
                    // Transform finite X and Y clip bounds separately so infinite
                    // unbounded axes (e.g. `Overflow::scroll_y()`) never produce
                    // `0.0 * inf = NaN` in matrix multiplication.
                    let sx = im.x_axis.x;
                    let sy = im.y_axis.y;
                    let tx = inv.translation.x;
                    let ty = inv.translation.y;
                    if sx >= 0.0 {
                        if r.rect.min.x.is_finite() {
                            clip_min.x = clip_min.x.max(sx * r.rect.min.x + tx);
                        }
                        if r.rect.max.x.is_finite() {
                            clip_max.x = clip_max.x.min(sx * r.rect.max.x + tx);
                        }
                    } else {
                        if r.rect.max.x.is_finite() {
                            clip_min.x = clip_min.x.max(sx * r.rect.max.x + tx);
                        }
                        if r.rect.min.x.is_finite() {
                            clip_max.x = clip_max.x.min(sx * r.rect.min.x + tx);
                        }
                    }
                    if sy >= 0.0 {
                        if r.rect.min.y.is_finite() {
                            clip_min.y = clip_min.y.max(sy * r.rect.min.y + ty);
                        }
                        if r.rect.max.y.is_finite() {
                            clip_max.y = clip_max.y.min(sy * r.rect.max.y + ty);
                        }
                    } else {
                        if r.rect.max.y.is_finite() {
                            clip_min.y = clip_min.y.max(sy * r.rect.max.y + ty);
                        }
                        if r.rect.min.y.is_finite() {
                            clip_max.y = clip_max.y.min(sy * r.rect.min.y + ty);
                        }
                    }
                }
            }
        }
    }
    if clip_max.x <= clip_min.x || clip_max.y <= clip_min.y {
        return Ok(None);
    }
    Ok(Some((
        logo_rect,
        Vec4::new(clip_min.x, clip_min.y, clip_max.x, clip_max.y),
    )))
}

fn build_composite_bundle(
    world: &mut World,
    primary_main_entity: MainEntity,
    window_size: (u32, u32),
    surface_format: TextureFormat,
) -> Option<(RenderBundle, CompositeStaticMeta)> {
    // Collect active UI views targeting the primary window.
    let mut views_meta = Vec::new();
    let mut needs_respecialize = false;
    {
        let sorted_cameras = world.get_resource::<SortedCameras>()?;
        let transparent_phases = world.get_resource::<ViewSortedRenderPhases<TransparentUi>>()?;
        for cam in &sorted_cameras.0 {
            let Some(bevy::camera::NormalizedRenderTarget::Window(win_ref)) = &cam.target else {
                continue;
            };
            if win_ref.entity() != primary_main_entity.entity() {
                continue;
            }
            let extracted_cam = world.get::<ExtractedCamera>(cam.entity)?;
            if extracted_cam.viewport.is_some() {
                return None;
            }
            let ui_cam_view = world.get::<UiCameraView>(cam.entity)?;
            let ui_view_entity = ui_cam_view.0;
            let extracted_view = world.get::<ExtractedView>(ui_view_entity)?;
            let view_offset = world.get::<ViewUniformOffset>(ui_view_entity)?;
            let anti_alias = matches!(
                world.get::<UiAntiAlias>(cam.entity),
                None | Some(UiAntiAlias::On)
            );
            let shadow_samples = world.get::<BoxShadowSamples>(cam.entity).map_or(4, |s| s.0);
            if let Some(phase) = transparent_phases.get(&extracted_view.retained_view_entity)
                && !phase.items.is_empty()
            {
                if extracted_view.target_format != surface_format {
                    needs_respecialize = true;
                }
                views_meta.push((
                    extracted_view.retained_view_entity,
                    view_offset.offset,
                    anti_alias,
                    shadow_samples,
                ));
            }
        }
    }
    if views_meta.is_empty() {
        return None;
    }

    let (id_ui, id_shadow, id_sky, id_forge, id_logo) = {
        let df_read = world.get_resource::<DrawFunctions<TransparentUi>>()?.read();
        (
            df_read.id::<DrawUi>(),
            df_read.id::<DrawBoxShadows>(),
            df_read.id::<DrawUiMaterial<ambience::SkyMaterial>>(),
            df_read.id::<DrawUiMaterial<ForgeMaterial>>(),
            df_read.id::<DrawUiMaterial<ambience::LogoMaterial>>(),
        )
    };

    // Specialize UI/Shadow/Forge pipelines for `surface_format` if needed.
    let mut ui_pipelines_for_view = Vec::with_capacity(views_meta.len());
    let mut shadow_pipelines_for_view = Vec::with_capacity(views_meta.len());
    let mut forge_pipeline_id = None;

    if needs_respecialize {
        world.resource_scope(|world, pipeline_cache: Mut<PipelineCache>| {
            world.resource_scope(|world, ui_pipeline: Mut<UiPipeline>| {
                if let Some(mut specs) =
                    world.get_resource_mut::<SpecializedRenderPipelines<UiPipeline>>()
                {
                    for &(_, _, anti_alias, _) in &views_meta {
                        ui_pipelines_for_view.push(specs.specialize(
                            &pipeline_cache,
                            &ui_pipeline,
                            UiPipelineKey {
                                target_format: surface_format,
                                anti_alias,
                            },
                        ));
                    }
                }
            });
            world.resource_scope(|world, shadow_pipeline: Mut<BoxShadowPipeline>| {
                if let Some(mut specs) =
                    world.get_resource_mut::<SpecializedRenderPipelines<BoxShadowPipeline>>()
                {
                    for &(_, _, _, shadow_samples) in &views_meta {
                        shadow_pipelines_for_view.push(specs.specialize(
                            &pipeline_cache,
                            &shadow_pipeline,
                            BoxShadowPipelineKey {
                                target_format: surface_format,
                                samples: shadow_samples,
                            },
                        ));
                    }
                }
            });
            world.resource_scope(|world, pipe: Mut<UiMaterialPipeline<ForgeMaterial>>| {
                if let Some(mut specs) = world.get_resource_mut::<SpecializedRenderPipelines<
                    UiMaterialPipeline<ForgeMaterial>,
                >>() {
                    forge_pipeline_id = Some(specs.specialize(
                        &pipeline_cache,
                        &pipe,
                        UiMaterialKey {
                            target_format: surface_format,
                            bind_group_data: (),
                        },
                    ));
                }
            });
        });
        if ui_pipelines_for_view.len() != views_meta.len()
            || shadow_pipelines_for_view.len() != views_meta.len()
        {
            return None;
        }
    }

    let logo_bounds = extract_logo_bounds(world, window_size).ok()?;
    let sky_logo = world.resource::<FastRenderCache>().sky_logo;
    let sky_image_id = sky_logo.sky_image?;

    // Ensure composite pipeline and offscreen static layer textures exist.
    let render_device = world.resource::<RenderDevice>().clone();
    let render_queue = world.resource::<RenderQueue>().clone();
    {
        let mut cache = world.resource_mut::<FastRenderCache>();
        ensure_composite_pipeline(&mut cache, &render_device, surface_format);
        ensure_layer_textures(&mut cache, &render_device, window_size, surface_format);
    }

    // Record static UI draws into `below_bundle` (before Logo) and `above_bundle` (after Logo).
    let make_bundle_enc = || {
        render_device
            .wgpu_device()
            .create_render_bundle_encoder(&RenderBundleEncoderDescriptor {
                label: Some("launcher_static_bake"),
                color_formats: &[Some(surface_format)],
                depth_stencil: None,
                sample_count: 1,
                multiview: None,
            })
    };

    let (below_bundle, above_bundle, has_above, past_logo, saw_sky) = {
        let transparent_phases = world.get_resource::<ViewSortedRenderPhases<TransparentUi>>()?;
        let pipeline_cache = world.get_resource::<PipelineCache>()?;
        let ui_meta = world.get_resource::<UiMeta>()?;
        let image_bind_groups = world.get_resource::<ImageNodeBindGroups>()?;
        let shadow_meta = world.get_resource::<BoxShadowMeta>()?;
        let forge_meta = world.get_resource::<UiMaterialMeta<ForgeMaterial>>()?;
        let forge_mats = world.get_resource::<RenderAssets<PreparedUiMaterial<ForgeMaterial>>>()?;

        let mut below_enc = make_bundle_enc();
        let mut above_enc = make_bundle_enc();
        let mut past_logo = false;
        let mut saw_sky = false;
        let mut has_above = false;

        #[derive(Default)]
        struct BakeEncoderState {
            pipeline: Option<bevy::render::render_resource::CachedRenderPipelineId>,
            bg0: Option<(BindGroupId, u32)>,
            bg1: Option<BindGroupId>,
            vb: Option<BufferId>,
            ib: Option<BufferId>,
        }

        let mut last_state = [BakeEncoderState::default(), BakeEncoderState::default()];

        for (view_idx, &(retained_view, view_offset, _, _)) in views_meta.iter().enumerate() {
            let phase = transparent_phases.get(&retained_view)?;
            let mut index = 0usize;
            while index < phase.items.len() {
                let item = &phase.items[index];
                let batch_range = item.batch_range();
                if batch_range.is_empty() {
                    index += 1;
                    continue;
                }
                let df = item.draw_function();
                let entity = item.entity();

                if df == id_sky {
                    if saw_sky || past_logo {
                        return None;
                    }
                    saw_sky = true;
                    index = batch_range.end as usize;
                    continue;
                }
                if df == id_logo {
                    if past_logo {
                        return None;
                    }
                    past_logo = true;
                    index = batch_range.end as usize;
                    continue;
                }

                let pid = if !needs_respecialize {
                    item.pipeline
                } else if df == id_ui {
                    ui_pipelines_for_view[view_idx]
                } else if df == id_shadow {
                    shadow_pipelines_for_view[view_idx]
                } else if df == id_forge {
                    forge_pipeline_id?
                } else {
                    return None;
                };

                let pipeline = pipeline_cache.get_render_pipeline(pid)?;
                let slot = usize::from(past_logo);
                if past_logo {
                    has_above = true;
                }
                let encoder = if past_logo {
                    &mut above_enc
                } else {
                    &mut below_enc
                };
                let state = &mut last_state[slot];

                if state.pipeline != Some(pid) {
                    encoder.set_pipeline(pipeline);
                    state.pipeline = Some(pid);
                }

                if df == id_ui {
                    let batch = world.get::<UiBatch>(entity)?;
                    let view_bg = ui_meta.view_bind_group()?;
                    let tex_bg = image_bind_groups.values.get(&batch.image)?;
                    let vb = ui_meta.vertex_buffer()?;
                    let ib = ui_meta.index_buffer()?;

                    let bg0_key = (view_bg.id(), view_offset);
                    if state.bg0 != Some(bg0_key) {
                        encoder.set_bind_group(0, &**view_bg, &[view_offset]);
                        state.bg0 = Some(bg0_key);
                    }
                    if state.bg1 != Some(tex_bg.id()) {
                        encoder.set_bind_group(1, &**tex_bg, &[]);
                        state.bg1 = Some(tex_bg.id());
                    }
                    if state.vb != Some(vb.id()) {
                        encoder.set_vertex_buffer(0, *vb.slice(..));
                        state.vb = Some(vb.id());
                    }
                    if state.ib != Some(ib.id()) {
                        encoder.set_index_buffer(*ib.slice(..), IndexFormat::Uint32);
                        state.ib = Some(ib.id());
                    }
                    encoder.draw_indexed(batch.range.clone(), 0, 0..1);
                } else if df == id_shadow {
                    let batch = world.get::<UiShadowsBatch>(entity)?;
                    let view_bg = shadow_meta.view_bind_group()?;
                    let vb = shadow_meta.vertex_buffer()?;
                    let ib = shadow_meta.index_buffer()?;

                    let bg0_key = (view_bg.id(), view_offset);
                    if state.bg0 != Some(bg0_key) {
                        encoder.set_bind_group(0, &**view_bg, &[view_offset]);
                        state.bg0 = Some(bg0_key);
                    }
                    if state.vb != Some(vb.id()) {
                        encoder.set_vertex_buffer(0, *vb.slice(..));
                        state.vb = Some(vb.id());
                    }
                    if state.ib != Some(ib.id()) {
                        encoder.set_index_buffer(*ib.slice(..), IndexFormat::Uint32);
                        state.ib = Some(ib.id());
                    }
                    encoder.draw_indexed(batch.range.clone(), 0, 0..1);
                } else if df == id_forge {
                    let batch = world.get::<UiMaterialBatch<ForgeMaterial>>(entity)?;
                    let view_bg = forge_meta.view_bind_group()?;
                    let mat = forge_mats.get(batch.material)?;
                    let vb = forge_meta.vertex_buffer()?;

                    let bg0_key = (view_bg.id(), view_offset);
                    if state.bg0 != Some(bg0_key) {
                        encoder.set_bind_group(0, &**view_bg, &[view_offset]);
                        state.bg0 = Some(bg0_key);
                    }
                    if state.bg1 != Some(mat.bind_group.id()) {
                        encoder.set_bind_group(1, &*mat.bind_group, &[]);
                        state.bg1 = Some(mat.bind_group.id());
                    }
                    if state.vb != Some(vb.id()) {
                        encoder.set_vertex_buffer(0, *vb.slice(..));
                        state.vb = Some(vb.id());
                    }
                    encoder.draw(batch.range.clone(), 0..1);
                } else {
                    return None;
                }

                index = batch_range.end as usize;
            }
        }

        (
            below_enc.finish(&RenderBundleDescriptor {
                label: Some("launcher_bake_below"),
            }),
            above_enc.finish(&RenderBundleDescriptor {
                label: Some("launcher_bake_above"),
            }),
            has_above,
            past_logo,
            saw_sky,
        )
    };

    if !saw_sky {
        return None;
    }

    // Bake `below_view` and (if non-empty) `above_view` once right now.
    let gpu_images = world.get_resource::<RenderAssets<GpuImage>>()?;
    let landscape_gpu = gpu_images.get(sky_image_id)?;
    let art_size = Vec2::new(
        landscape_gpu.texture_descriptor.size.width as f32,
        landscape_gpu.texture_descriptor.size.height as f32,
    );
    let (has_logo, logo_rect, logo_clip, logo_view) = if past_logo {
        match (logo_bounds, sky_logo.logo_image) {
            (Some((rect, clip)), Some(logo_id)) => {
                let logo_gpu = gpu_images.get(logo_id)?;
                (true, rect, clip, &logo_gpu.texture_view)
            }
            _ => (false, Vec4::ZERO, Vec4::ZERO, &landscape_gpu.texture_view),
        }
    } else {
        (false, Vec4::ZERO, Vec4::ZERO, &landscape_gpu.texture_view)
    };
    let static_meta = CompositeStaticMeta {
        art_size,
        has_above,
        has_logo,
        logo_rect,
        logo_clip,
    };

    let cache = world.resource::<FastRenderCache>();
    let comp = cache.composite.as_ref()?;
    let layers = cache.layers.as_ref()?;

    {
        let mut bake_enc = render_device.create_command_encoder(&CommandEncoderDescriptor {
            label: Some("launcher_static_bake_encoder"),
        });
        {
            let mut pass = bake_enc.begin_render_pass(&RenderPassDescriptor {
                label: Some("launcher_bake_below_pass"),
                color_attachments: &[Some(RenderPassColorAttachment {
                    view: &layers.below_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations {
                        load: LoadOp::Clear(WgpuColor::TRANSPARENT),
                        store: StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.execute_bundles(std::iter::once(&below_bundle));
        }
        if has_above {
            let mut pass = bake_enc.begin_render_pass(&RenderPassDescriptor {
                label: Some("launcher_bake_above_pass"),
                color_attachments: &[Some(RenderPassColorAttachment {
                    view: &layers.above_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations {
                        load: LoadOp::Clear(WgpuColor::TRANSPARENT),
                        store: StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.execute_bundles(std::iter::once(&above_bundle));
        }
        render_queue.submit([bake_enc.finish()]);
    }

    let bind_group = render_device.create_bind_group(
        Some("launcher_fast_composite_bg"),
        &comp.layout,
        &[
            BindGroupEntry {
                binding: 0,
                resource: comp.params_buffer.as_entire_binding(),
            },
            BindGroupEntry {
                binding: 1,
                resource: BindingResource::TextureView(&landscape_gpu.texture_view),
            },
            BindGroupEntry {
                binding: 2,
                resource: BindingResource::Sampler(&comp.sampler),
            },
            BindGroupEntry {
                binding: 3,
                resource: BindingResource::TextureView(&layers.below_view),
            },
            BindGroupEntry {
                binding: 4,
                resource: BindingResource::TextureView(&layers.above_view),
            },
            BindGroupEntry {
                binding: 5,
                resource: BindingResource::TextureView(logo_view),
            },
        ],
    );

    let mut enc =
        render_device
            .wgpu_device()
            .create_render_bundle_encoder(&RenderBundleEncoderDescriptor {
                label: Some("launcher_fast_composite_bundle"),
                color_formats: &[Some(surface_format)],
                depth_stencil: None,
                sample_count: 1,
                multiview: None,
            });
    enc.set_pipeline(&comp.pipeline);
    enc.set_bind_group(0, &*bind_group, &[]);
    enc.draw(0..3, 0..1);
    Some((
        enc.finish(&RenderBundleDescriptor {
            label: Some("launcher_fast_composite_bundle"),
        }),
        static_meta,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::math::Affine2;

    #[test]
    fn clip_bounds_handles_infinite_scroll_axes() {
        let mut world = World::new();
        let mut extracted = ExtractedUiMaterialNodes::<ambience::LogoMaterial>::default();
        let main_entity = MainEntity::from(Entity::from_bits(1));
        let render_entity = Entity::from_bits(2);
        let mut clip = CalculatedClip::default();
        clip.push_rect(
            Rect::new(f32::NEG_INFINITY, -200.0, f32::INFINITY, 200.0),
            Affine2::from_translation(Vec2::new(-260.0, -300.0)),
        );
        let mut subnodes = bevy::ecs::entity::EntityIndexMap::default();
        subnodes.insert(
            render_entity,
            bevy::ui_render::ExtractedUiMaterialNode {
                stack_index: 1,
                transform: Affine2::from_translation(Vec2::new(260.0, 180.0)),
                rect: Rect::new(0.0, 0.0, 400.0, 100.0),
                border: BorderRect::ZERO,
                border_radius: [[0.0; 4]; 2],
                material: AssetId::default(),
                clip: Some(clip),
            },
        );
        extracted
            .uinodes
            .insert(main_entity, (Entity::from_bits(3), subnodes));
        world.insert_resource(extracted);

        let result = extract_logo_bounds(&world, (880, 860))
            .expect("axis-aligned scroll clip must succeed")
            .expect("logo must remain visible");
        let (logo_rect, logo_clip) = result;
        assert!(logo_rect.is_finite());
        assert!(logo_clip.is_finite());
        assert!((logo_rect.x - 60.0).abs() < 1e-3);
        assert!((logo_rect.y - 130.0).abs() < 1e-3);
        assert!((logo_clip.x - 0.0).abs() < 1e-3);
        assert!((logo_clip.y - 100.0).abs() < 1e-3);
        assert!((logo_clip.z - 880.0).abs() < 1e-3);
        assert!((logo_clip.w - 500.0).abs() < 1e-3);
    }

    #[test]
    fn composite_frame_bytes_preserves_roc_and_tft_moods() {
        let meta = CompositeStaticMeta {
            art_size: Vec2::new(1920.0, 1080.0),
            has_above: false,
            has_logo: true,
            logo_rect: Vec4::new(60.0, 130.0, 1.0 / 400.0, 1.0 / 100.0),
            logo_clip: Vec4::new(0.0, 0.0, 880.0, 860.0),
        };
        for frost_setting in [0.0f32, 1.0f32] {
            let snap = SkyLogoSnapshot {
                sky_image: None,
                sky_settings: Vec4::new(frost_setting, 0.0, 1.0, 1.0),
                sky_look: Vec4::ZERO,
                logo_image: None,
                logo_settings: Vec4::new(1.0, 1.0, 0.0, 0.0),
            };
            let bytes = build_composite_frame_bytes(12.345, (880, 860), &snap, &meta);
            let mut floats = [0.0f32; 44];
            for (i, chunk) in bytes.as_chunks::<4>().0.iter().enumerate() {
                floats[i] = f32::from_le_bytes(*chunk);
                assert!(floats[i].is_finite(), "uniform float {i} was not finite");
            }
            // flags.x = t, flags.y = frost, flags.z = has_above, flags.w = has_logo
            assert!((floats[0] - 12.345).abs() < 1e-5);
            assert!((floats[1] - frost_setting).abs() < 1e-5);
            assert_eq!(floats[2], 0.0);
            assert_eq!(floats[3], 1.0);
            // post_scale = 1.0
            assert!((floats[11] - 1.0).abs() < 1e-5);
        }
    }

    #[test]
    fn settled_frames_still_run_full_updates() {
        let mut world = World::new();
        let win = world.spawn((Window::default(), PrimaryWindow)).id();
        let window = world.get::<Window>(win).unwrap();
        let ready = LauncherFastState {
            settled_frames: 2,
            bundle_ready: true,
            last_full_update: Some(bevy::platform::time::Instant::now()),
            primary_window: Some(win),
            window_size: (window.physical_width(), window.physical_height()),
            present_mode: Some(window.present_mode),
            ..default()
        };
        world.insert_resource(ready);
        assert!(can_run_fast(&world));

        // Art that is still loading only arrives through full updates.
        world.resource_mut::<LauncherFastState>().bundle_ready = false;
        assert!(!can_run_fast(&world));

        let mut state = world.resource_mut::<LauncherFastState>();
        state.bundle_ready = true;
        state.last_full_update =
            bevy::platform::time::Instant::now().checked_sub(FULL_UPDATE_INTERVAL);
        assert!(!can_run_fast(&world));
    }

    #[test]
    fn only_the_launcher_presents_without_vsync() {
        let mut app = App::new();
        app.add_systems(Update, super::super::uncap_launcher);
        let win = app
            .world_mut()
            .spawn((Window::default(), PrimaryWindow))
            .id();
        let panel = app
            .world_mut()
            .spawn((LauncherPanel, Visibility::Visible))
            .id();
        let mode = |app: &App| app.world().get::<Window>(win).unwrap().present_mode;
        app.update();
        assert_eq!(mode(&app), PresentMode::AutoNoVsync);
        app.world_mut().entity_mut(panel).insert(Visibility::Hidden);
        app.update();
        assert_eq!(mode(&app), PresentMode::default());
    }

    #[test]
    fn pending_input_events_disable_fast_path() {
        let mut world = World::new();
        let win = world
            .spawn((
                Window {
                    resolution: (880u32, 860u32).into(),
                    present_mode: PresentMode::AutoNoVsync,
                    ..default()
                },
                PrimaryWindow,
            ))
            .id();
        world.insert_resource(LauncherFastState {
            settled_frames: 2,
            fast_frame_active: true,
            bundle_ready: true,
            last_full_update: Some(bevy::platform::time::Instant::now()),
            primary_window: Some(win),
            window_size: (880, 860),
            present_mode: Some(PresentMode::AutoNoVsync),
            sky_logo: SkyLogoSnapshot::default(),
        });
        world.init_resource::<Messages<CursorMoved>>();
        assert!(can_run_fast(&world));

        world.write_message(CursorMoved {
            window: win,
            position: Vec2::new(100.0, 100.0),
            delta: None,
        });
        assert!(!can_run_fast(&world));
    }

    #[test]
    fn a_new_edition_still_being_read_keeps_full_updates_running() {
        use crate::native_campaign::Chapters;

        let mut world = World::new();
        world.add_schedule(Schedule::new(Main));
        world.init_resource::<Time>();
        world.init_resource::<Time<Real>>();
        world.init_resource::<Time<Virtual>>();
        world.insert_resource(LauncherFastState {
            bundle_ready: true,
            ..default()
        });
        world.insert_resource(ambience::AmbienceSettled(true));
        world.insert_resource(ambience::LookSettled(true));
        world.insert_resource(plate::PlateSettled(true));
        world.spawn((LauncherPanel, Visibility::Visible));
        world.spawn((Window::default(), PrimaryWindow));
        let fast_after_settling = |world: &mut World| {
            for _ in 0..4 {
                run_main_or_fast(world);
            }
            world.resource::<LauncherFastState>().fast_frame_active
        };

        world.insert_resource(Chapters::test_reading());
        assert!(!fast_after_settling(&mut world));
        world.insert_resource(Chapters::default());
        assert!(fast_after_settling(&mut world));
    }
}

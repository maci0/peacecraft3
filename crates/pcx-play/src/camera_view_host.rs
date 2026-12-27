//! Live camera on the owned game clock: target and field ramps from script
//! pans, setup applications and resets to the selected game camera.
//! Linear interpolation over the requested duration is a recreation choice.
use super::{Entry, Error, Failure, ObjectHost};
use crate::camera_input::Pose;
use pcx_objects::editor::camera::GameCamera;
use pcx_script::{HandleId, Value};
use std::collections::BTreeMap;

const NATIVES: [(&str, &[&str], &str, bool); 16] = [
    (
        "PanCameraToTimed",
        &["real", "real", "real"],
        "nothing",
        false,
    ),
    ("ResetToGameCamera", &["real"], "nothing", false),
    ("StopCamera", &[], "nothing", false),
    ("CameraSetSmoothingFactor", &["real"], "nothing", false),
    (
        "SetCameraQuickPosition",
        &["real", "real"],
        "nothing",
        false,
    ),
    ("GetCameraEyePositionLoc", &[], "location", true),
    ("GetCameraTargetPositionLoc", &[], "location", true),
    ("GetCameraTargetPositionX", &[], "real", true),
    ("GetCameraTargetPositionY", &[], "real", true),
    ("GetCameraField", &["camerafield"], "real", true),
    ("CameraSetSourceNoise", &["real", "real"], "nothing", false),
    (
        "CameraSetSourceNoiseEx",
        &["real", "real", "boolean"],
        "nothing",
        false,
    ),
    ("CameraSetTargetNoise", &["real", "real"], "nothing", false),
    (
        "CameraSetTargetNoiseEx",
        &["real", "real", "boolean"],
        "nothing",
        false,
    ),
    (
        TARGET_CONTROLLER,
        &["unit", "real", "real", "boolean"],
        "nothing",
        false,
    ),
    (
        SET_FIELD,
        &["camerafield", "real", "real"],
        "nothing",
        false,
    ),
];

const TARGET_CONTROLLER: &str = "SetCameraTargetController";
const SET_FIELD: &str = "SetCameraField";
/// `0x5e30e0` and `0x5e43a0` switch on selectors 0 to 9 and do nothing for others.
const LAST_CAMERA_FIELD_SELECTOR: i32 = 9;
const CONTROLLER_SET: &str = "a target controller unit is set; how the camera follows it and when a pan releases it are not decoded";

/// Fields whose `GetCameraField` result is in radians. The selected `Blizzard.j`
/// `GetCurrentCameraSetup` scales exactly these by `bj_RADTODEG` before
/// `CameraSetupSetField`, which takes degrees. Stored values stay in degrees.
const ANGLE_FIELDS: [&str; 4] = [
    "CAMERA_FIELD_ANGLE_OF_ATTACK",
    "CAMERA_FIELD_FIELD_OF_VIEW",
    "CAMERA_FIELD_ROLL",
    "CAMERA_FIELD_ROTATION",
];
/// The selected script's own default game-camera roll; `[Camera]` has no roll key.
const DEFAULT_ROLL: &str = "bj_CAMERA_DEFAULT_ROLL";

#[derive(Clone, Copy, Debug)]
struct Ramp<const N: usize> {
    from: [f32; N],
    to: [f32; N],
    start: f64,
    duration: f64,
}

impl<const N: usize> Ramp<N> {
    fn fixed(value: [f32; N], now: f64) -> Self {
        Self {
            from: value,
            to: value,
            start: now,
            duration: 0.0,
        }
    }
    fn at(&self, now: f64) -> [f32; N] {
        let t = if self.duration > 0.0 {
            ((now - self.start) / self.duration).clamp(0.0, 1.0) as f32
        } else {
            1.0
        };
        std::array::from_fn(|i| self.from[i] + (self.to[i] - self.from[i]) * t)
    }
    fn retarget(&mut self, to: [f32; N], now: f64, duration: f32) {
        *self = Self {
            from: self.at(now),
            to,
            start: now,
            duration: f64::from(duration.max(0.0)),
        };
    }
}

/// A timed move from the initial stand-in. With no stand-in the ramp is already there.
fn seed_target(fallback: Option<[f32; 2]>, to: [f32; 2], now: f64, duration: f32) -> Ramp<2> {
    let Some(from) = fallback else {
        return Ramp::fixed(to, now);
    };
    let mut ramp = Ramp::fixed(from, now);
    ramp.retarget(to, now, duration);
    ramp
}

/// State `SetCameraTargetController` writes into the camera object (`0x5e3740`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TargetController {
    pub unit: HandleId,
    /// Offset stored at camera `+0x50` and `+0x54`; `+0x58` is zeroed.
    pub offset: [f32; 2],
    /// Stored at camera `+0x48`. `+0x4c` is zero for this native.
    pub inherit_orientation: bool,
}

pub(super) struct CameraView {
    target: Option<Ramp<2>>,
    fields: BTreeMap<i32, Ramp<1>>,
    game: Vec<(i32, f32)>,
    smoothing: Option<f32>,
    quick: Option<[f32; 2]>,
    scroll_rates: [f32; 2],
    /// Last `CameraSetSourceNoise`/`Ex` magnitude and velocity. No shake samples.
    source_noise: Option<[f32; 2]>,
    source_noise_vert_only: bool,
    /// Last `CameraSetTargetNoise`/`Ex` magnitude and velocity. No shake samples.
    target_noise: Option<[f32; 2]>,
    target_noise_vert_only: bool,
    /// Last `SetCameraTargetController` call. The camera does not follow it yet.
    controller: Option<TargetController>,
}

/// Script camera fields named by the selected common, paired with the game camera.
fn game_fields(camera: &GameCamera) -> [(&'static str, f32); 6] {
    [
        ("CAMERA_FIELD_ANGLE_OF_ATTACK", camera.angle_of_attack),
        ("CAMERA_FIELD_FIELD_OF_VIEW", camera.field_of_view),
        ("CAMERA_FIELD_ROTATION", camera.rotation),
        ("CAMERA_FIELD_TARGET_DISTANCE", camera.distance),
        ("CAMERA_FIELD_FARZ", camera.far_z),
        ("CAMERA_FIELD_ZOFFSET", camera.height),
    ]
}

impl ObjectHost {
    /// Requires camera setups and the game clock. Game-camera fields resolve
    /// through the selected `CAMERA_FIELD_*` constants, not built-in numbers.
    pub fn admit_camera_view(&mut self, camera: &GameCamera) -> Result<(), Error> {
        let name = "ResetToGameCamera";
        let fail = |reason| self.inner.error(name, Failure::CameraSetupObject(reason));
        if self.camera_view.is_some() || self.camera_setups.is_none() {
            return Err(fail("requires camera setups, once"));
        }
        let now = self
            .timer_game_time()
            .ok_or_else(|| fail("game clock required"))?;
        for (native, args, result, constant) in NATIVES {
            if self.inner.program.natives().get(native).is_none() {
                continue;
            }
            Self::contract_in(&self.inner, native, args, result, constant, None, false)?;
        }
        let mut game = Vec::new();
        for (global, value) in game_fields(camera) {
            game.push((self.camera_field_constant(global)?, value));
        }
        if let Some(roll) = self.default_roll()? {
            game.push((self.camera_field_constant("CAMERA_FIELD_ROLL")?, roll));
        }
        let fields = game
            .iter()
            .map(|&(field, value)| (field, Ramp::fixed([value], now)))
            .collect();
        self.camera_view = Some(CameraView {
            target: None,
            fields,
            game,
            smoothing: None,
            quick: None,
            scroll_rates: [camera.forward_rate, camera.strafe_rate],
            source_noise: None,
            source_noise_vert_only: false,
            target_noise: None,
            target_noise_vert_only: false,
            controller: None,
        });
        Ok(())
    }

    /// `bj_CAMERA_DEFAULT_ROLL` when the selected script declares it.
    fn default_roll(&self) -> Result<Option<f32>, Error> {
        let Some(declared) = self
            .inner
            .program
            .globals()
            .iter()
            .find(|g| g.name == DEFAULT_ROLL && g.is_constant && !g.array)
        else {
            return Ok(None);
        };
        let fail = |reason| self.inner.error(DEFAULT_ROLL, Failure::UnitState(reason));
        let init = declared
            .init
            .as_ref()
            .ok_or_else(|| fail("missing initializer"))?;
        let mut work = 4096;
        let roll = crate::playercolor_host::integer(init, 64, &mut work)
            .map_err(|failure| self.inner.error(DEFAULT_ROLL, failure))?;
        Ok(Some(roll as f32))
    }

    fn camera_field_constant(&self, global: &str) -> Result<i32, Error> {
        self.source_constant_enumerand(global, "camerafield")
    }

    fn camera_field_by_global(&self, global: &str, now: f64) -> Result<Option<f32>, Error> {
        let field = self.camera_field_constant(global)?;
        Ok(self
            .camera_view
            .as_ref()
            .and_then(|view| view.fields.get(&field))
            .map(|ramp| ramp.at(now)[0]))
    }

    /// Current target. A script pan wins. With no pan, the local player's
    /// assigned start location stands in for the initial game camera, then the
    /// start location whose index is that player, then the lowest index. That
    /// stand-in is a recreation, not a decoded native default. None when
    /// neither a ramp nor a start location exists.
    pub fn camera_target(&self) -> Option<[f32; 2]> {
        let now = self.timer_game_time()?;
        let view = self.camera_view.as_ref()?;
        match view.target {
            Some(ramp) => Some(ramp.at(now)),
            None => self.initial_camera_target(),
        }
    }

    /// Start location used when no script pan has set the camera target.
    fn initial_camera_target(&self) -> Option<[f32; 2]> {
        let locations = self.map_config()?.start_locations.as_slice();
        if locations.is_empty() {
            return None;
        }
        let preferred = self.local_player_number().map(|number| {
            self.local_player_settings()
                .and_then(|row| row.start_location)
                .unwrap_or(number)
        });
        let chosen = preferred
            .and_then(|index| locations.iter().find(|row| row.index == index))
            .or_else(|| locations.iter().min_by_key(|row| row.index));
        chosen.map(|row| [row.x, row.y])
    }

    /// Current value of a loaded `camerafield` handle.
    pub fn camera_field(&self, field: HandleId) -> Result<Option<f32>, Error> {
        let name = "SetCameraField";
        let Entry::Symbolic { kind, enumerand } = self.inner.entry(field)? else {
            return Err(self.inner.error(name, Failure::WrongFamily));
        };
        if kind != "camerafield" {
            return Err(self.inner.error(name, Failure::WrongFamily));
        }
        let (Some(view), Some(now)) = (&self.camera_view, self.timer_game_time()) else {
            return Ok(None);
        };
        Ok(view.fields.get(enumerand).map(|ramp| ramp.at(now)[0]))
    }

    /// Selected `[CameraRates]` forward and strafe scroll rates.
    pub fn camera_scroll_rates(&self) -> Option<[f32; 2]> {
        Some(self.camera_view.as_ref()?.scroll_rates)
    }

    /// Last executed source-noise magnitude and velocity, if any call stored one.
    pub fn camera_source_noise(&self) -> Option<[f32; 2]> {
        self.camera_view.as_ref()?.source_noise
    }

    /// Whether the last source-noise call requested vertical-only shaking.
    pub fn camera_source_noise_vert_only(&self) -> Option<bool> {
        let view = self.camera_view.as_ref()?;
        view.source_noise.map(|_| view.source_noise_vert_only)
    }

    /// Whether the last target-noise call requested vertical-only shaking.
    pub fn camera_target_noise_vert_only(&self) -> Option<bool> {
        let view = self.camera_view.as_ref()?;
        view.target_noise.map(|_| view.target_noise_vert_only)
    }

    /// `SetCameraField` (`0x4a71a0`) calls `0x5e30e0(field, value, duration, 1)` on the
    /// camera: the flag marks the value as degrees. The routine drops any ramp on that
    /// field (`0x5e43a0`), then sets the field at once when the duration is below an
    /// epsilon (`0xe8df60`) or ramps it. Selectors above 9 do nothing. The easing is
    /// the same recreation choice `CameraSetupApplyForceDuration` uses.
    fn set_camera_field(&mut self, args: &[Value]) -> Result<Value, Error> {
        let name = SET_FIELD;
        let [
            Value::Handle(field),
            Value::Real(value),
            Value::Real(duration),
        ] = args
        else {
            return Err(self.inner.error(name, Failure::Signature));
        };
        if !value.is_finite() || !duration.is_finite() {
            return Err(self.inner.error(
                name,
                Failure::CameraSetupObject("finite value and duration required"),
            ));
        }
        let Entry::Symbolic { kind, enumerand } = self.inner.entry(*field)? else {
            return Err(self.inner.error(name, Failure::WrongFamily));
        };
        if kind != "camerafield" {
            return Err(self.inner.error(name, Failure::WrongFamily));
        }
        let enumerand = *enumerand;
        if !(0..=LAST_CAMERA_FIELD_SELECTOR).contains(&enumerand) {
            return Ok(Value::Null);
        }
        self.apply_camera_view(&[(enumerand, *value)], None, *duration);
        Ok(Value::Null)
    }

    /// Last accepted `SetCameraTargetController` call, if any.
    pub fn camera_target_controller(&self) -> Option<TargetController> {
        self.camera_view.as_ref()?.controller
    }

    /// `SetCameraTargetController` (`0x4a7370`). A null or removed unit ends the call
    /// with no write (`0x483940` gives no object). Otherwise `0x5e3740` stores the
    /// unit, the offset and the orientation flag in the camera object.
    fn set_target_controller(&mut self, args: &[Value]) -> Result<Value, Error> {
        let name = TARGET_CONTROLLER;
        let [
            unit,
            Value::Real(x),
            Value::Real(y),
            Value::Bool(inherit_orientation),
        ] = args
        else {
            return Err(self.inner.error(name, Failure::Signature));
        };
        if !x.is_finite() || !y.is_finite() {
            return Err(self
                .inner
                .error(name, Failure::CameraSetupObject("finite offsets required")));
        }
        let unit = match unit {
            Value::Null => return Ok(Value::Null),
            Value::Handle(unit) => *unit,
            _ => return Err(self.inner.error(name, Failure::WrongFamily)),
        };
        match self.inner.entry(unit)? {
            Entry::Unit { .. } => {}
            Entry::RemovedUnit { .. } => return Ok(Value::Null),
            _ => return Err(self.inner.error(name, Failure::WrongFamily)),
        }
        let view = self.camera_view.as_mut().expect("admitted camera view");
        view.controller = Some(TargetController {
            unit,
            offset: [*x, *y],
            inherit_orientation: *inherit_orientation,
        });
        Ok(Value::Null)
    }

    /// Last executed target-noise magnitude and velocity, if any call stored one.
    pub fn camera_target_noise(&self) -> Option<[f32; 2]> {
        self.camera_view.as_ref()?.target_noise
    }

    /// Player scrolling: an immediate target change, cancelling a running pan.
    pub fn scroll_camera(&mut self, to: [f32; 2]) -> Result<(), Error> {
        let fail = |reason| {
            self.inner
                .error("camera scroll", Failure::CameraSetupObject(reason))
        };
        let now = self.timer_game_time().ok_or_else(|| fail("game clock"))?;
        if !to.iter().all(|v| v.is_finite()) {
            return Err(fail("finite target required"));
        }
        let view = self.camera_view.as_mut().ok_or_else(|| fail("no camera"))?;
        view.target = Some(Ramp::fixed(to, now));
        Ok(())
    }

    /// Player zoom or rotation: the game camera takes `pose`, so `ResetToGameCamera`
    /// returns to it, and the live distance, angle of attack and rotation ease there
    /// over `duration`. Linear easing and the shared game clock are recreation choices.
    pub fn ease_player_camera(&mut self, pose: Pose, duration: f32) -> Result<(), Error> {
        let fail = |reason| {
            self.inner
                .error("camera zoom", Failure::CameraSetupObject(reason))
        };
        let values = [pose.distance, pose.angle_of_attack, pose.rotation];
        if !duration.is_finite() || !values.iter().all(|v| v.is_finite()) {
            return Err(fail("finite pose and duration required"));
        }
        let now = self.timer_game_time().ok_or_else(|| fail("game clock"))?;
        let fields = [
            ("CAMERA_FIELD_TARGET_DISTANCE", pose.distance),
            ("CAMERA_FIELD_ANGLE_OF_ATTACK", pose.angle_of_attack),
            ("CAMERA_FIELD_ROTATION", pose.rotation),
        ]
        .map(|(global, value)| {
            self.camera_field_constant(global)
                .map(|field| (field, value))
        })
        .into_iter()
        .collect::<Result<Vec<_>, _>>()?;
        let view = self.camera_view.as_mut().ok_or_else(|| fail("no camera"))?;
        for (field, value) in fields {
            match view.game.iter_mut().find(|(known, _)| *known == field) {
                Some(game) => game.1 = value,
                None => view.game.push((field, value)),
            }
            view.fields
                .entry(field)
                .or_insert(Ramp::fixed([value], now))
                .retarget([value], now, duration);
        }
        Ok(())
    }

    /// Setup application: fields and optional target ramp over `duration`.
    pub(super) fn apply_camera_view(
        &mut self,
        fields: &[(i32, f32)],
        target: Option<[f32; 2]>,
        duration: f32,
    ) {
        let fallback = self.initial_camera_target();
        let (Some(now), Some(view)) = (self.timer_game_time(), self.camera_view.as_mut()) else {
            return;
        };
        for &(field, value) in fields {
            view.fields
                .entry(field)
                .or_insert(Ramp::fixed([value], now))
                .retarget([value], now, duration);
        }
        if let Some(to) = target {
            match &mut view.target {
                Some(ramp) => ramp.retarget(to, now, duration),
                None => view.target = Some(seed_target(fallback, to, now, duration)),
            }
        }
    }

    pub(super) fn camera_view_native(
        &mut self,
        name: &str,
        args: &[Value],
    ) -> Option<Result<Value, Error>> {
        self.camera_view.as_ref()?;
        if !NATIVES.iter().any(|&(n, ..)| n == name) {
            return None;
        }
        self.inner.program.natives().get(name)?;
        Some((|| {
            let fail = |reason| self.inner.error(name, Failure::CameraSetupObject(reason));
            let now = self.timer_game_time().ok_or_else(|| fail("game clock"))?;
            if name == "GetCameraField" {
                let [Value::Handle(field)] = args else {
                    return Err(self.inner.error(name, Failure::Signature));
                };
                let value = self
                    .camera_field(*field)?
                    .ok_or_else(|| fail("camera field has no value"))?;
                let Entry::Symbolic { enumerand, .. } = self.inner.entry(*field)? else {
                    return Err(self.inner.error(name, Failure::WrongFamily));
                };
                let enumerand = *enumerand;
                for angle in ANGLE_FIELDS {
                    if self.camera_field_constant(angle).ok() == Some(enumerand) {
                        return Ok(Value::Real(value.to_radians()));
                    }
                }
                return Ok(Value::Real(value));
            }
            if name == TARGET_CONTROLLER {
                return self.set_target_controller(args);
            }
            if name == SET_FIELD {
                return self.set_camera_field(args);
            }
            if matches!(name, "CameraSetSourceNoiseEx" | "CameraSetTargetNoiseEx") {
                let [magnitude, velocity, Value::Bool(vert_only)] = args else {
                    return Err(self.inner.error(name, Failure::Signature));
                };
                let (Some(magnitude), Some(velocity)) = (
                    magnitude.as_real().filter(|r| r.is_finite()),
                    velocity.as_real().filter(|r| r.is_finite()),
                ) else {
                    return Err(fail("finite reals required"));
                };
                let view = self.camera_view.as_mut().expect("admitted");
                if name == "CameraSetSourceNoiseEx" {
                    view.source_noise = Some([magnitude, velocity]);
                    view.source_noise_vert_only = *vert_only;
                } else {
                    view.target_noise = Some([magnitude, velocity]);
                    view.target_noise_vert_only = *vert_only;
                }
                return Ok(Value::Null);
            }
            let reals = args
                .iter()
                .map(|v| v.as_real().filter(|r| r.is_finite()))
                .collect::<Option<Vec<_>>>()
                .ok_or_else(|| fail("finite reals required"))?;
            let fallback = self.initial_camera_target();
            if name == "GetCameraEyePositionLoc" {
                if !reals.is_empty() {
                    return Err(self.inner.error(name, Failure::Signature));
                }
                if self
                    .camera_view
                    .as_ref()
                    .expect("admitted")
                    .controller
                    .is_some()
                {
                    return Err(fail(CONTROLLER_SET));
                }
                let distance = self
                    .camera_field_by_global("CAMERA_FIELD_TARGET_DISTANCE", now)?
                    .ok_or_else(|| fail("camera distance is unset"))?;
                let attack = self
                    .camera_field_by_global("CAMERA_FIELD_ANGLE_OF_ATTACK", now)?
                    .ok_or_else(|| fail("camera angle of attack is unset"))?;
                let rotation = self
                    .camera_field_by_global("CAMERA_FIELD_ROTATION", now)?
                    .ok_or_else(|| fail("camera rotation is unset"))?;
                let target = self
                    .camera_view
                    .as_ref()
                    .expect("admitted")
                    .target
                    .map(|ramp| ramp.at(now))
                    .or(fallback)
                    .ok_or_else(|| fail("camera target is unset"))?;
                // Source Z-up offset matching campaign_camera.rs:540..550 (`eye = target - forward * distance`).
                let (_, cos_attack) = attack.to_radians().sin_cos();
                let (sin_rotation, cos_rotation) = rotation.to_radians().sin_cos();
                let eye = [
                    target[0] - cos_attack * cos_rotation * distance,
                    target[1] - cos_attack * sin_rotation * distance,
                ];
                if !eye.iter().all(|v| v.is_finite()) {
                    return Err(fail("camera eye position overflow"));
                }
                return self
                    .inner
                    .allocate(Entry::Location { point: Some(eye) }, name)
                    .map(Value::Handle);
            }
            let view = self.camera_view.as_mut().expect("admitted");
            match (name, reals.as_slice()) {
                (
                    "PanCameraToTimed"
                    | "SetCameraQuickPosition"
                    | "GetCameraTargetPositionX"
                    | "GetCameraTargetPositionY"
                    | "GetCameraTargetPositionLoc",
                    _,
                ) if view.controller.is_some() => return Err(fail(CONTROLLER_SET)),
                ("StopCamera", []) => {
                    // Legacy 0x4ac290 -> 0x5e4320(1) cancels target panning and all field ramps.
                    if let Some(ramp) = view.target.as_mut() {
                        *ramp = Ramp::fixed(ramp.at(now), now);
                    }
                    for ramp in view.fields.values_mut() {
                        *ramp = Ramp::fixed(ramp.at(now), now);
                    }
                }
                ("PanCameraToTimed", &[x, y, duration]) => match &mut view.target {
                    Some(ramp) => ramp.retarget([x, y], now, duration),
                    None => {
                        view.target = Some(seed_target(fallback, [x, y], now, duration));
                    }
                },
                ("ResetToGameCamera", &[duration]) => {
                    for &(field, value) in &view.game {
                        view.fields
                            .entry(field)
                            .or_insert(Ramp::fixed([value], now))
                            .retarget([value], now, duration);
                    }
                }
                ("CameraSetSmoothingFactor", &[factor]) => view.smoothing = Some(factor),
                ("SetCameraQuickPosition", &[x, y]) => view.quick = Some([x, y]),
                ("CameraSetSourceNoise", &[magnitude, velocity]) => {
                    view.source_noise = Some([magnitude, velocity]);
                    view.source_noise_vert_only = false;
                }
                ("CameraSetTargetNoise", &[magnitude, velocity]) => {
                    view.target_noise = Some([magnitude, velocity]);
                    view.target_noise_vert_only = false;
                }
                ("GetCameraTargetPositionX" | "GetCameraTargetPositionY", []) => {
                    let point = view
                        .target
                        .map(|ramp| ramp.at(now))
                        .or(fallback)
                        .ok_or_else(|| fail("camera target is unset"))?;
                    return Ok(Value::Real(point[usize::from(name.ends_with('Y'))]));
                }
                ("GetCameraTargetPositionLoc", []) => {
                    let point = view
                        .target
                        .map(|ramp| ramp.at(now))
                        .or(fallback)
                        .ok_or_else(|| fail("camera target is unset"))?;
                    return self
                        .inner
                        .allocate(Entry::Location { point: Some(point) }, name)
                        .map(Value::Handle);
                }
                _ => return Err(self.inner.error(name, Failure::Signature)),
            }
            Ok(Value::Null)
        })())
    }
}

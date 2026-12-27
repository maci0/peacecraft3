//! Running time of day on the owned game clock, rated by the selected `[Misc]` profile.
use super::{Entry, Error, Failure, ObjectHost};
use crate::native_game_clock::Point;
use crate::script_random::real;
use pcx_objects::editor::misc::DayCycle;
use pcx_script::{Value, ast::Expr, ast::Literal};

const SET: &str = "SetFloatGameState";
const NATIVES: [(&str, &[&str], &str); 4] = [
    (SET, &["fgamestate", "real"], "nothing"),
    ("SuspendTimeOfDay", &["boolean"], "nothing"),
    ("SetTimeOfDayScale", &["real"], "nothing"),
    ("GetTimeOfDayScale", &[], "real"),
];

/// Native soft-float time-of-day state matching `0x800d80` / `0x8b7660`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct NativeTimeOfDay {
    base_rate_bits: u32,
    day_hours_bits: u32,
    hour_bits: u32,
    scale_bits: u32,
    origin: Point,
}

/// Computes elapsed time between two native queue points (`0x8b7660`):
/// `soft_sub(now.local, origin.local)` flushed to `0.0` below `minimum_bits`,
/// plus `(now.cycle - origin.cycle) * cycle_bits` when cycles differ.
pub(super) fn native_elapsed_bits(
    now: Point,
    origin: Point,
    minimum_bits: u32,
    cycle_bits: u32,
) -> Option<u32> {
    let mut diff = real::sub(now.local, origin.local).ok()?;
    if f32::from_bits(real::abs(diff)) < f32::from_bits(minimum_bits) {
        diff = 0;
    }
    if now.cycle != origin.cycle {
        let delta_cycles = (now.cycle as i32).wrapping_sub(origin.cycle as i32);
        let cycles = real::from_i32(delta_cycles).ok()?;
        let wrap_delta = real::mul(cycle_bits, cycles).ok()?;
        diff = real::add(diff, wrap_delta).ok()?;
    }
    Some(diff)
}

impl NativeTimeOfDay {
    fn hour_bits_at(
        &self,
        now: Point,
        suspended: bool,
        minimum_bits: u32,
        cycle_bits: u32,
    ) -> Option<u32> {
        if suspended {
            return Some(self.hour_bits);
        }
        let dt = native_elapsed_bits(now, self.origin, minimum_bits, cycle_bits)?;
        if f32::from_bits(dt) <= 0.0 {
            return Some(self.hour_bits);
        }
        let rate = real::mul(self.base_rate_bits, self.scale_bits).ok()?;
        let delta = real::mul(rate, dt).ok()?;
        let mut raw = real::add(self.hour_bits, delta).ok()?;
        let day = f32::from_bits(self.day_hours_bits);
        if day > 0.0 {
            let mut value = f32::from_bits(raw);
            if value >= day || value < 0.0 {
                let wraps = (value / day).floor();
                if wraps.is_finite() && wraps.abs() <= f32::from(i16::MAX) {
                    let offset =
                        real::mul(self.day_hours_bits, real::from_i32(wraps as i32).ok()?).ok()?;
                    raw = real::sub(raw, offset).ok()?;
                    value = f32::from_bits(raw);
                    if value >= day {
                        raw = real::sub(raw, self.day_hours_bits).ok()?;
                    } else if value < 0.0 {
                        raw = real::add(raw, self.day_hours_bits).ok()?;
                    }
                }
            }
        }
        Some(raw)
    }

    fn rebase(&mut self, now: Point, suspended: bool, minimum_bits: u32, cycle_bits: u32) {
        if let Some(hour_bits) = self.hour_bits_at(now, suspended, minimum_bits, cycle_bits) {
            self.hour_bits = hour_bits;
            self.origin = now;
        }
    }
}

/// `hour` holds at game time `since`; later hours project linearly from it.
pub(super) struct TimeOfDay {
    hours_per_second: f64,
    day_hours: f64,
    hour: f64,
    since: f64,
    scale: f64,
    suspended: bool,
    /// `[dawn, dusk)` in hours from the stock `bj_TOD_DAWN`/`bj_TOD_DUSK` globals, when the script declares them.
    day_window: Option<[f64; 2]>,
    /// Present when both native game clock and numeric policy are admitted at startup.
    native: Option<NativeTimeOfDay>,
}

impl TimeOfDay {
    fn hour_at(&self, now: f64) -> f64 {
        let elapsed = now - self.since;
        if self.suspended || elapsed <= 0.0 {
            return self.hour;
        }
        (self.hour + elapsed * self.scale * self.hours_per_second).rem_euclid(self.day_hours)
    }
    fn rebase(&mut self, now: f64) {
        self.hour = self.hour_at(now);
        self.since = now;
    }
    /// Seconds in `[from, to)` whose hour lies in the day window. The hour is linear
    /// between rebases, so the window edges are crossed at exact times, and each
    /// piece between crossings is classified by its midpoint.
    fn daytime_between(&self, from: f64, to: f64, [dawn, dusk]: [f64; 2]) -> f64 {
        if to <= from {
            return 0.0;
        }
        let inside = |hour: f64| hour >= dawn && hour < dusk;
        let start = self.hour_at(from);
        let rate = if self.suspended {
            0.0
        } else {
            self.scale * self.hours_per_second
        };
        if rate == 0.0 {
            return if inside(start) { to - from } else { 0.0 };
        }
        let end = start + rate * (to - from);
        let (low, high) = (start.min(end), start.max(end));
        let mut cuts = vec![from, to];
        for edge in [dawn, dusk] {
            let first = ((low - edge) / self.day_hours).floor() as i64;
            let last = ((high - edge) / self.day_hours).ceil() as i64;
            for cycle in first..=last {
                let hour = edge + cycle as f64 * self.day_hours;
                if hour > low && hour < high {
                    cuts.push(from + (hour - start) / rate);
                }
            }
        }
        cuts.sort_by(f64::total_cmp);
        cuts.windows(2)
            .filter(|w| w[1] > w[0])
            .map(|w| {
                let mid = (w[0] + w[1]) / 2.0;
                let hour = (start + rate * (mid - from)).rem_euclid(self.day_hours);
                if inside(hour) { w[1] - w[0] } else { 0.0 }
            })
            .sum()
    }
}

impl ObjectHost {
    /// Starts from the startup clock's hour and scale. The cycle runs until
    /// `SuspendTimeOfDay(true)`: an unsuspended start is a recreation choice.
    pub fn admit_time_of_day(&mut self, cycle: &DayCycle) -> Result<(), Error> {
        let fail = |reason| self.inner.error(SET, Failure::ClockState(reason));
        let (Some(clock), Some(now)) = (&self.startup_clock, self.timer_game_time()) else {
            return Err(fail("startup clock and game time required"));
        };
        if self.time_of_day.is_some() {
            return Err(fail("already admitted"));
        }
        let source = self
            .inner
            .program
            .natives()
            .get("GetFloatGameState")
            .map(|n| n.source.clone())
            .ok_or_else(|| fail("GetFloatGameState declaration required"))?;
        for (name, args, result) in NATIVES {
            Self::contract(&self.inner, name, args, result, false, None)?;
            if self.inner.program.natives().get(name).map(|n| &n.source) != Some(&source) {
                return Err(self.inner.error(name, Failure::Source));
            }
        }
        let day_window = self
            .stock_real_constant("bj_TOD_DAWN")
            .zip(self.stock_real_constant("bj_TOD_DUSK"))
            .map(|(dawn, dusk)| [dawn, dusk]);
        let native = self
            .native_game_point()
            .zip(self.numeric.as_ref())
            .and_then(|(origin, numeric)| {
                let day_hours_bits = real::from_f32(cycle.day_hours).ok()?;
                let day_length_bits = real::from_f32(cycle.day_length).ok()?;
                let base_rate_bits = numeric.division(day_hours_bits, day_length_bits).ok()?;
                let hour_bits = real::from_f32(clock.input.hour()).ok()?;
                let scale_bits = real::from_f32(clock.input.scale()).ok()?;
                Some(NativeTimeOfDay {
                    base_rate_bits,
                    day_hours_bits,
                    hour_bits,
                    scale_bits,
                    origin,
                })
            });
        let state = TimeOfDay {
            hours_per_second: f64::from(cycle.day_hours) / f64::from(cycle.day_length),
            day_hours: f64::from(cycle.day_hours),
            hour: f64::from(clock.input.hour()),
            since: now,
            scale: f64::from(clock.input.scale()),
            suspended: false,
            day_window,
            native,
        };
        self.time_of_day = Some(state);
        Ok(())
    }

    /// A real literal initializer of a selected constant global, e.g. `bj_TOD_DAWN`.
    pub(super) fn stock_real_constant(&self, name: &str) -> Option<f64> {
        let global = self
            .inner
            .program
            .globals()
            .iter()
            .find(|g| g.name == name && g.is_constant && !g.array)?;
        match &global.init {
            Some(Expr::Literal(Literal::Real(real), _)) => Some(real.value),
            _ => None,
        }
    }

    /// Seconds of game time in `[from, to)` inside the stock day window. `Ok(None)` when the
    /// clock or the script's dawn/dusk constants are not admitted. A span starting before the
    /// last rebase cannot be classified from the stored hour, so it is refused.
    pub(super) fn daytime_between(&self, from: f64, to: f64) -> Result<Option<f64>, String> {
        let Some(state) = self.time_of_day.as_ref() else {
            return Ok(None);
        };
        if from < state.since {
            return Err("span predates the time-of-day rebase".into());
        }
        Ok(state
            .day_window
            .map(|window| state.daytime_between(from, to, window)))
    }

    fn native_time_of_day_params(&self) -> Option<(Point, u32, u32)> {
        let now = self.native_game_point()?;
        let rules = self.native_game_clock.as_ref()?.rules();
        Some((
            now,
            rules.simple.minimum.to_bits(),
            rules.simple.cycle.to_bits(),
        ))
    }

    fn native_time_of_day_bits(&self, state: &TimeOfDay) -> Option<u32> {
        let native = state.native?;
        let (now, minimum_bits, cycle_bits) = self.native_time_of_day_params()?;
        native.hour_bits_at(now, state.suspended, minimum_bits, cycle_bits)
    }

    /// Current fraction of the day in 0..1, or None before admission.
    pub fn day_fraction(&self) -> Option<f32> {
        let state = self.time_of_day.as_ref()?;
        let hour = if let Some(bits) = self.native_time_of_day_bits(state) {
            f64::from(f32::from_bits(bits))
        } else {
            state.hour_at(self.timer_game_time()?)
        };
        Some((hour / state.day_hours).rem_euclid(1.0) as f32)
    }

    /// Current hour, or None before admission.
    pub fn time_of_day(&self) -> Option<f32> {
        let state = self.time_of_day.as_ref()?;
        if let Some(bits) = self.native_time_of_day_bits(state) {
            return Some(f32::from_bits(bits));
        }
        let now = self.timer_game_time()?;
        Some(state.hour_at(now) as f32)
    }

    pub(super) fn natural_sleep_night(&self) -> Option<bool> {
        let state = self.time_of_day.as_ref()?;
        let [dawn, dusk] = state.day_window?;
        let hour = if let Some(bits) = self.native_time_of_day_bits(state) {
            f64::from(f32::from_bits(bits))
        } else {
            state.hour_at(self.timer_game_time()?)
        };
        Some(hour < dawn || hour >= dusk)
    }

    pub(super) fn time_of_day_native(
        &mut self,
        name: &str,
        args: &[Value],
    ) -> Option<Result<Value, Error>> {
        self.time_of_day.as_ref()?;
        if !NATIVES.iter().any(|&(n, ..)| n == name) {
            return None;
        }
        Some((|| {
            let fail = |reason| self.inner.error(name, Failure::ClockState(reason));
            let now = self
                .timer_game_time()
                .ok_or_else(|| fail("game time missing"))?;
            let finite = |v: &Value| {
                v.as_real()
                    .filter(|r| r.is_finite())
                    .map(f64::from)
                    .ok_or_else(|| fail("finite real required"))
            };
            let selector = self.startup_clock.as_ref().map(|c| c.selector);
            let value = match (name, args) {
                (SET, [Value::Handle(id), value]) => {
                    match self.inner.entry(*id)? {
                        Entry::Symbolic { kind, enumerand }
                            if kind == "fgamestate" && Some(*enumerand) == selector => {}
                        Entry::Symbolic { kind, .. } if kind == "fgamestate" => {
                            return Err(fail("unsupported game state"));
                        }
                        _ => return Err(self.inner.error(name, Failure::WrongFamily)),
                    }
                    let hour = finite(value)?;
                    let native_params = self.native_time_of_day_params();
                    self.advance_unit_regen(now)?;
                    let state = self.time_of_day.as_mut().expect("admitted");
                    state.hour = hour;
                    state.since = now;
                    if let (Some(native), Some((point, _, _))) =
                        (state.native.as_mut(), native_params)
                        && let Ok(bits) = real::from_f32(hour as f32)
                    {
                        native.hour_bits = bits;
                        native.origin = point;
                    }
                    Value::Null
                }
                ("SuspendTimeOfDay", [Value::Bool(suspended)]) => {
                    let native_params = self.native_time_of_day_params();
                    self.advance_unit_regen(now)?;
                    let state = self.time_of_day.as_mut().expect("admitted");
                    if let (Some(native), Some((point, min_bits, cycle_bits))) =
                        (state.native.as_mut(), native_params)
                    {
                        native.rebase(point, state.suspended, min_bits, cycle_bits);
                    }
                    state.rebase(now);
                    state.suspended = *suspended;
                    Value::Null
                }
                ("SetTimeOfDayScale", [value]) => {
                    let scale = finite(value)?;
                    let native_params = self.native_time_of_day_params();
                    self.advance_unit_regen(now)?;
                    let state = self.time_of_day.as_mut().expect("admitted");
                    if let (Some(native), Some((point, min_bits, cycle_bits))) =
                        (state.native.as_mut(), native_params)
                    {
                        native.rebase(point, state.suspended, min_bits, cycle_bits);
                        if let Ok(bits) = real::from_f32(scale as f32) {
                            native.scale_bits = bits;
                        }
                    }
                    state.rebase(now);
                    state.scale = scale;
                    Value::Null
                }
                ("GetTimeOfDayScale", []) => {
                    let state = self.time_of_day.as_ref().expect("admitted");
                    let value = if let Some(native) = state.native
                        && self.native_game_point().is_some()
                    {
                        f32::from_bits(native.scale_bits)
                    } else {
                        state.scale as f32
                    };
                    Value::Real(value)
                }
                _ => return Err(self.inner.error(name, Failure::Signature)),
            };
            Ok(value)
        })())
    }
}

#[cfg(test)]
mod tests {
    use super::{NativeTimeOfDay, TimeOfDay, native_elapsed_bits};
    use crate::native_game_clock::Point;
    use crate::script_random::real;

    /// A 480 s day of 24 hours, with the stock 6:00 to 18:00 window.
    fn clock(hour: f64, scale: f64, suspended: bool) -> TimeOfDay {
        TimeOfDay {
            hours_per_second: 24.0 / 480.0,
            day_hours: 24.0,
            hour,
            since: 0.0,
            scale,
            suspended,
            day_window: Some([6.0, 18.0]),
            native: None,
        }
    }

    #[test]
    fn daytime_integrates_exact_window_crossings_and_ignores_chunking() {
        let forward = clock(5.0, 1.0, false);
        // 5:00 to 29:00 crosses dawn and dusk once each: twelve hours at 0.05 h/s.
        assert!((forward.daytime_between(0.0, 480.0, [6.0, 18.0]) - 240.0).abs() < 1e-9);
        let chunked: f64 = (0..480)
            .step_by(7)
            .map(|s| {
                let (from, to) = (f64::from(s), f64::from((s + 7).min(480)));
                forward.daytime_between(from, to, [6.0, 18.0])
            })
            .sum();
        assert!((chunked - 240.0).abs() < 1e-9, "{chunked}");
        // Negative scale runs backwards: 7:00 to 6:00 is day, the night wraps, then 18:00 to 7:00.
        let backward = clock(7.0, -1.0, false);
        assert!((backward.daytime_between(0.0, 480.0, [6.0, 18.0]) - 240.0).abs() < 1e-9);
    }

    #[test]
    fn suspended_or_stopped_clock_holds_its_hour() {
        assert_eq!(
            clock(5.0, 1.0, true).daytime_between(0.0, 480.0, [6.0, 18.0]),
            0.0
        );
        assert_eq!(
            clock(12.0, 1.0, true).daytime_between(0.0, 480.0, [6.0, 18.0]),
            480.0
        );
        assert_eq!(
            clock(12.0, 0.0, false).daytime_between(0.0, 480.0, [6.0, 18.0]),
            480.0
        );
        assert_eq!(
            clock(5.0, 0.0, false).daytime_between(0.0, 480.0, [6.0, 18.0]),
            0.0
        );
        assert_eq!(
            clock(12.0, 1.0, false).daytime_between(5.0, 5.0, [6.0, 18.0]),
            0.0
        );
    }

    #[test]
    fn spans_split_at_each_rebase_compose_to_the_scripted_clock() {
        // Rate +0.05 h/s from 5:00 to 10:00 at t=100 (80 s of day), then a scale change
        // to -1 at t=100 from 10:00: 10:00 to 6:00 is day (80 s), and 18:00 to 15:00 at
        // t=420 to t=480 is day (60 s). The second span is 140 s, the total 220 s.
        let before = clock(5.0, 1.0, false);
        let after = TimeOfDay {
            hour: before.hour_at(100.0),
            since: 100.0,
            scale: -1.0,
            ..clock(0.0, 0.0, false)
        };
        let window = [6.0, 18.0];
        assert!((before.daytime_between(0.0, 100.0, window) - 80.0).abs() < 1e-9);
        assert!((after.daytime_between(100.0, 480.0, window) - 140.0).abs() < 1e-9);
        let split = after.daytime_between(100.0, 300.0, window)
            + after.daytime_between(300.0, 480.0, window);
        assert!((split - 140.0).abs() < 1e-9, "{split}");
    }

    #[test]
    fn native_time_of_day_uses_soft_float_dt_flush_wrap_and_rebase() {
        let min_bits = 0.0001_f32.to_bits();
        let cycle_bits = 300.0_f32.to_bits();
        let origin = Point {
            cycle: 0,
            local: 1.0_f32.to_bits(),
        };
        // Differences strictly below `minimum` flush to zero (0x8b7680..0x8b769b).
        assert_eq!(
            native_elapsed_bits(
                Point {
                    cycle: 0,
                    local: 1.00005_f32.to_bits(),
                },
                origin,
                min_bits,
                cycle_bits,
            ),
            Some(0)
        );
        // Differences across queue wrap cycles add `(now.cycle - origin.cycle) * cycle_span`.
        let cross = native_elapsed_bits(
            Point {
                cycle: 2,
                local: 11.0_f32.to_bits(),
            },
            origin,
            min_bits,
            cycle_bits,
        )
        .unwrap();
        let expected_dt = real::add(
            real::sub(11.0_f32.to_bits(), 1.0_f32.to_bits()).unwrap(),
            real::mul(cycle_bits, real::from_i32(2).unwrap()).unwrap(),
        )
        .unwrap();
        assert_eq!(cross, expected_dt);

        // Soft-float evaluation matches `soft_add(base, soft_mul(soft_mul(rate, scale), dt))`.
        let mut tod = NativeTimeOfDay {
            base_rate_bits: 0.05_f32.to_bits(),
            day_hours_bits: 24.0_f32.to_bits(),
            hour_bits: 6.0_f32.to_bits(),
            scale_bits: 1.5_f32.to_bits(),
            origin,
        };
        let target = Point {
            cycle: 0,
            local: 41.0_f32.to_bits(),
        };
        let got = tod
            .hour_bits_at(target, false, min_bits, cycle_bits)
            .unwrap();
        let dt = real::sub(target.local, origin.local).unwrap();
        let rate = real::mul(tod.base_rate_bits, tod.scale_bits).unwrap();
        let expected = real::add(tod.hour_bits, real::mul(rate, dt).unwrap()).unwrap();
        assert_eq!(got, expected);

        // Suspended clock holds base hour unchanged.
        assert_eq!(
            tod.hour_bits_at(target, true, min_bits, cycle_bits),
            Some(tod.hour_bits)
        );

        // Midnight wrap brings hour >= 24.0 into [0, 24) via soft-float subtraction.
        tod.rebase(target, false, min_bits, cycle_bits);
        assert_eq!(tod.origin, target);
        assert_eq!(tod.hour_bits, expected);
        tod.hour_bits = 23.0_f32.to_bits();
        tod.scale_bits = 1.0_f32.to_bits();
        let after_midnight = Point {
            cycle: 0,
            local: 81.0_f32.to_bits(),
        };
        let wrapped = tod
            .hour_bits_at(after_midnight, false, min_bits, cycle_bits)
            .unwrap();
        assert_eq!(f32::from_bits(wrapped), 1.0);
    }
}

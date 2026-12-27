//! Bounded CPU simulation and triangle-strip mesh builder for MDX `RIBB` ribbon emitters.
//!
//! Record layout matches `docs/re-notes/004-mdx.md` (`RIBB` section: `node + 52 + tracks`,
//! verified across 715 shipped records). Native emitter-blade axis, colour component order
//! and alpha falloff curve remain open fidelity questions: this module preserves the
//! authored colour triple verbatim, applies game-space `-Z` gravity, and exposes the
//! emitter blade axis explicitly (defaulting to local Y matching MDX ribbon conventions).
use pcx_mdl::{AnimTrack, KeyTrack, NO_ID, Ribbon, sample_scalar};
use std::collections::VecDeque;
use std::time::Duration;

/// Caller-supplied allocation and work bounds for ribbon simulation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub max_emitters: usize,
    pub max_edges_per_emitter: usize,
    pub max_keys: usize,
    pub max_ticks: usize,
    pub tick: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_emitters: 64,
            max_edges_per_emitter: 256,
            max_keys: 16_384,
            max_ticks: 240,
            tick: Duration::from_nanos(8_333_333),
        }
    }
}

/// Model-space axis along which `height_above` and `height_below` extend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BladeAxis {
    #[default]
    LocalY,
    LocalZ,
}

impl BladeAxis {
    fn offset(self, height: f32) -> [f32; 3] {
        match self {
            Self::LocalY => [0.0, height, 0.0],
            Self::LocalZ => [0.0, 0.0, height],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("ribbon {source_name} emitter {object_id:?}: {reason}")]
    Invalid {
        source_name: String,
        object_id: Option<u32>,
        reason: &'static str,
    },
    #[error("ribbon {source_name} emitter {object_id:?}: budget exceeded: {what}")]
    Budget {
        source_name: String,
        object_id: Option<u32>,
        what: &'static str,
    },
}

fn invalid(source: &str, object_id: Option<u32>, reason: &'static str) -> Error {
    Error::Invalid {
        source_name: source.to_owned(),
        object_id,
        reason,
    }
}

fn budget(source: &str, object_id: Option<u32>, what: &'static str) -> Error {
    Error::Budget {
        source_name: source.to_owned(),
        object_id,
        what,
    }
}

#[derive(Debug, Clone)]
struct CheckedTrack {
    track: AnimTrack,
    global_duration: Option<u32>,
}

impl CheckedTrack {
    fn from_key_track(
        source: &str,
        object_id: u32,
        key: &KeyTrack,
        globals: &[u32],
    ) -> Result<Self, Error> {
        let expected_len = (key.count as usize)
            .checked_mul(key.stride)
            .ok_or_else(|| invalid(source, Some(object_id), "track byte length overflow"))?;
        if expected_len != key.raw.len() || key.stride == 0 {
            return Err(invalid(
                source,
                Some(object_id),
                "track byte length mismatch",
            ));
        }
        let mut prev_frame = None;
        for chunk in key.raw.chunks_exact(key.stride) {
            let frame = u32::from_le_bytes(chunk[..4].try_into().unwrap());
            if prev_frame.is_some_and(|prev| frame < prev) {
                return Err(invalid(source, Some(object_id), "unordered track keys"));
            }
            if chunk[4..]
                .as_chunks::<4>()
                .0
                .iter()
                .any(|bytes| !f32::from_le_bytes(*bytes).is_finite())
            {
                return Err(invalid(source, Some(object_id), "nonfinite track key"));
            }
            prev_frame = Some(frame);
        }
        let global_duration = if key.global_seq_id == NO_ID {
            None
        } else {
            let duration = globals
                .get(key.global_seq_id as usize)
                .copied()
                .ok_or_else(|| invalid(source, Some(object_id), "missing global sequence"))?;
            if duration == 0 {
                return Err(invalid(
                    source,
                    Some(object_id),
                    "zero-duration global sequence",
                ));
            }
            Some(duration)
        };
        Ok(Self {
            track: AnimTrack {
                magic: key.magic,
                count: key.count,
                interpolation: key.interpolation,
                global_seq_id: key.global_seq_id,
                raw: key.raw.clone(),
            },
            global_duration,
        })
    }

    fn sample(&self, frame: u32, elapsed_ms: u64) -> f32 {
        let t = self
            .global_duration
            .map_or(frame, |duration| (elapsed_ms % u64::from(duration)) as u32);
        sample_scalar(&self.track, t)
    }
}

/// Validated static definition of one `RIBB` emitter.
#[derive(Debug, Clone)]
pub struct EmitterProfile {
    pub object_id: u32,
    pub parent_id: i32,
    pub material_id: u32,
    pub height_above: f32,
    pub height_below: f32,
    pub alpha: f32,
    pub colour: [f32; 3],
    pub edge_lifetime: f32,
    pub edges_per_second: u32,
    pub texture_slot: u32,
    pub texture_rows: u32,
    pub texture_cols: u32,
    pub gravity: f32,
    visibility: Option<CheckedTrack>,
    above: Option<CheckedTrack>,
    below: Option<CheckedTrack>,
}

/// Validated set of ribbon emitters belonging to one model.
#[derive(Debug, Clone)]
pub struct Plan {
    source: String,
    profiles: Vec<EmitterProfile>,
    limits: Limits,
    axis: BladeAxis,
}

impl Plan {
    /// Validate every `RIBB` record against material count, global sequences and budgets.
    pub fn checked(
        ribbons: &[Ribbon],
        material_count: usize,
        globals: &[u32],
        source: &str,
        limits: Limits,
        axis: BladeAxis,
    ) -> Result<Self, Error> {
        if limits.max_emitters == 0
            || limits.max_edges_per_emitter < 2
            || limits.max_ticks == 0
            || limits.tick.is_zero()
        {
            return Err(invalid(source, None, "invalid ribbon limits"));
        }
        if ribbons.len() > limits.max_emitters {
            return Err(budget(source, None, "emitter count"));
        }
        let mut total_keys = 0usize;
        let mut profiles = Vec::new();
        profiles
            .try_reserve_exact(ribbons.len())
            .map_err(|_| budget(source, None, "emitter allocation"))?;
        for r in ribbons {
            let id = Some(r.object_id);
            if (r.material_id as usize) >= material_count {
                return Err(invalid(source, id, "material id out of bounds"));
            }
            if !r.height_above.is_finite()
                || !r.height_below.is_finite()
                || !r.alpha.is_finite()
                || !(0.0..=1.0).contains(&r.alpha)
                || r.colour.iter().any(|c| !c.is_finite())
                || !r.edge_lifetime.is_finite()
                || r.edge_lifetime <= 0.0
                || !r.gravity.is_finite()
            {
                return Err(invalid(
                    source,
                    id,
                    "nonfinite or out-of-range ribbon scalar",
                ));
            }
            if r.edges_per_second == 0 || r.texture_rows == 0 || r.texture_cols == 0 {
                return Err(invalid(source, id, "zero emission rate or texture grid"));
            }
            let mut visibility = None;
            let mut above = None;
            let mut below = None;
            for track in &r.tracks {
                total_keys = total_keys
                    .checked_add(track.count as usize)
                    .filter(|&n| n <= limits.max_keys)
                    .ok_or_else(|| budget(source, id, "track key count"))?;
                let checked = CheckedTrack::from_key_track(source, r.object_id, track, globals)?;
                match &track.magic {
                    b"KRVS" if visibility.is_none() => visibility = Some(checked),
                    b"KRHA" if above.is_none() => above = Some(checked),
                    b"KRHB" if below.is_none() => below = Some(checked),
                    _ => return Err(invalid(source, id, "duplicate or unsupported ribbon track")),
                }
            }
            profiles.push(EmitterProfile {
                object_id: r.object_id,
                parent_id: r.parent_id,
                material_id: r.material_id,
                height_above: r.height_above,
                height_below: r.height_below,
                alpha: r.alpha,
                colour: r.colour,
                edge_lifetime: r.edge_lifetime,
                edges_per_second: r.edges_per_second,
                texture_slot: r.texture_slot,
                texture_rows: r.texture_rows,
                texture_cols: r.texture_cols,
                gravity: r.gravity,
                visibility,
                above,
                below,
            });
        }
        Ok(Self {
            source: source.to_owned(),
            profiles,
            limits,
            axis,
        })
    }

    #[must_use]
    pub fn source(&self) -> &str {
        &self.source
    }

    #[must_use]
    pub fn profiles(&self) -> &[EmitterProfile] {
        &self.profiles
    }
}

/// One ribbon blade edge recorded at emission time.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Edge {
    top: [f32; 3],
    bottom: [f32; 3],
    age: f32,
}

/// Triangle-list vertex buffers produced for one ribbon emitter.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RibbonMesh {
    pub positions: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub colors: Vec<[f32; 4]>,
    pub indices: Vec<u32>,
}

#[derive(Debug, Clone)]
struct EmitterState {
    edges: VecDeque<Edge>,
    accumulator: f32,
}

/// Live deterministic state for all ribbon emitters of one model instance.
#[derive(Debug, Clone)]
pub struct Simulation {
    plan: Plan,
    emitters: Vec<EmitterState>,
    remainder: Duration,
}

impl Simulation {
    #[must_use]
    pub fn new(plan: Plan) -> Self {
        let count = plan.profiles.len();
        Self {
            plan,
            emitters: vec![
                EmitterState {
                    edges: VecDeque::new(),
                    accumulator: 0.0,
                };
                count
            ],
            remainder: Duration::ZERO,
        }
    }

    pub fn reset(&mut self) {
        self.remainder = Duration::ZERO;
        for emitter in &mut self.emitters {
            emitter.edges.clear();
            emitter.accumulator = 0.0;
        }
    }

    /// Advance every emitter by `delta` using fixed ticks bounded by `Limits::max_ticks`.
    /// `node_transforms` supplies each emitter's `(matrix_col_major, pivot)` at the current pose.
    pub fn advance(
        &mut self,
        delta: Duration,
        frame: u32,
        elapsed_ms: u64,
        node_transforms: &[([f32; 16], [f32; 3])],
    ) -> Result<(), Error> {
        if node_transforms.len() != self.plan.profiles.len() {
            return Err(invalid(
                &self.plan.source,
                None,
                "node transform count mismatch",
            ));
        }
        let total = self
            .remainder
            .checked_add(delta)
            .ok_or_else(|| budget(&self.plan.source, None, "clock overflow"))?;
        let tick_ns = self.plan.limits.tick.as_nanos();
        let total_ticks = total.as_nanos() / tick_ns;
        self.remainder = Duration::from_nanos((total.as_nanos() % tick_ns) as u64);
        let dt = self.plan.limits.tick.as_secs_f32();
        let ticks = if total_ticks > self.plan.limits.max_ticks as u128 {
            // Bound CPU work on long frame stalls while preserving exact expiration
            // of any edges older than the skipped interval.
            let skipped = total_ticks - self.plan.limits.max_ticks as u128;
            let skipped_secs = (skipped.min(u32::MAX as u128) as f32) * dt;
            for (profile, state) in self.plan.profiles.iter().zip(&mut self.emitters) {
                for edge in &mut state.edges {
                    edge.age += skipped_secs;
                }
                while state
                    .edges
                    .back()
                    .is_some_and(|edge| edge.age >= profile.edge_lifetime)
                {
                    state.edges.pop_back();
                }
            }
            self.plan.limits.max_ticks
        } else {
            total_ticks as usize
        };
        for _ in 0..ticks {
            for (index, (profile, state)) in self
                .plan
                .profiles
                .iter()
                .zip(&mut self.emitters)
                .enumerate()
            {
                let (matrix, pivot) = node_transforms[index];
                if matrix.iter().chain(&pivot).any(|v| !v.is_finite()) {
                    return Err(invalid(
                        &self.plan.source,
                        Some(profile.object_id),
                        "nonfinite node transform",
                    ));
                }
                for edge in &mut state.edges {
                    edge.age += dt;
                }
                while state
                    .edges
                    .back()
                    .is_some_and(|edge| edge.age >= profile.edge_lifetime)
                {
                    state.edges.pop_back();
                }
                let visible = profile
                    .visibility
                    .as_ref()
                    .is_none_or(|track| track.sample(frame, elapsed_ms) > 0.0);
                if !visible {
                    state.accumulator = 0.0;
                    continue;
                }
                state.accumulator += dt * profile.edges_per_second as f32;
                if state.accumulator >= 1.0 {
                    state.accumulator = state.accumulator.fract();
                    let above = profile
                        .above
                        .as_ref()
                        .map_or(profile.height_above, |t| t.sample(frame, elapsed_ms));
                    let below = profile
                        .below
                        .as_ref()
                        .map_or(profile.height_below, |t| t.sample(frame, elapsed_ms));
                    if !above.is_finite() || !below.is_finite() {
                        return Err(invalid(
                            &self.plan.source,
                            Some(profile.object_id),
                            "nonfinite sampled ribbon height",
                        ));
                    }
                    let top_local = add3(pivot, self.plan.axis.offset(above));
                    let bot_local = add3(pivot, self.plan.axis.offset(-below));
                    if state.edges.len() >= self.plan.limits.max_edges_per_emitter {
                        state.edges.pop_back();
                    }
                    state.edges.push_front(Edge {
                        top: transform_point(matrix, top_local),
                        bottom: transform_point(matrix, bot_local),
                        age: 0.0,
                    });
                }
            }
        }
        Ok(())
    }

    /// Build the triangle-list mesh for emitter `index`. Returns an empty mesh when fewer than
    /// two live edges exist.
    pub fn build_mesh(&self, index: usize) -> Result<RibbonMesh, Error> {
        let profile = self
            .plan
            .profiles
            .get(index)
            .ok_or_else(|| invalid(&self.plan.source, None, "emitter index out of bounds"))?;
        let state = &self.emitters[index];
        let edge_count = state.edges.len();
        if edge_count < 2 {
            return Ok(RibbonMesh::default());
        }
        let cols = profile.texture_cols as f32;
        let rows = profile.texture_rows as f32;
        let col = (profile.texture_slot % profile.texture_cols) as f32;
        let row = ((profile.texture_slot / profile.texture_cols) % profile.texture_rows) as f32;
        let u0 = col / cols;
        let u_span = 1.0 / cols;
        let v0 = row / rows;
        let v1 = (row + 1.0) / rows;
        let mut mesh = RibbonMesh {
            positions: Vec::with_capacity(edge_count * 2),
            uvs: Vec::with_capacity(edge_count * 2),
            colors: Vec::with_capacity(edge_count * 2),
            indices: Vec::with_capacity((edge_count - 1) * 6),
        };
        for (i, edge) in state.edges.iter().enumerate() {
            let t = (edge.age / profile.edge_lifetime).clamp(0.0, 1.0);
            let drop = 0.5 * profile.gravity * edge.age * edge.age;
            let u = u0 + t * u_span;
            let color = [
                profile.colour[0],
                profile.colour[1],
                profile.colour[2],
                profile.alpha * (1.0 - t),
            ];
            mesh.positions
                .push([edge.top[0], edge.top[1], edge.top[2] - drop]);
            mesh.positions
                .push([edge.bottom[0], edge.bottom[1], edge.bottom[2] - drop]);
            mesh.uvs.push([u, v0]);
            mesh.uvs.push([u, v1]);
            mesh.colors.push(color);
            mesh.colors.push(color);
            if i + 1 < edge_count {
                let base = (i * 2) as u32;
                mesh.indices.extend_from_slice(&[
                    base,
                    base + 1,
                    base + 2,
                    base + 2,
                    base + 1,
                    base + 3,
                ]);
            }
        }
        Ok(mesh)
    }

    #[must_use]
    pub fn live_edges(&self, index: usize) -> usize {
        self.emitters.get(index).map_or(0, |e| e.edges.len())
    }
}

fn add3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn transform_point(m: [f32; 16], p: [f32; 3]) -> [f32; 3] {
    [
        m[0] * p[0] + m[4] * p[1] + m[8] * p[2] + m[12],
        m[1] * p[0] + m[5] * p[1] + m[9] * p[2] + m[13],
        m[2] * p[0] + m[6] * p[1] + m[10] * p[2] + m[14],
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use pcx_mdl::Interpolation;

    fn identity() -> [f32; 16] {
        [
            1.0, 0.0, 0.0, 0.0, // col 0
            0.0, 1.0, 0.0, 0.0, // col 1
            0.0, 0.0, 1.0, 0.0, // col 2
            0.0, 0.0, 0.0, 1.0, // col 3
        ]
    }

    fn translated(x: f32, y: f32, z: f32) -> [f32; 16] {
        let mut m = identity();
        m[12] = x;
        m[13] = y;
        m[14] = z;
        m
    }

    fn synthetic_ribbon() -> Ribbon {
        Ribbon {
            offset: 0,
            total_size: 156,
            node_size: 96,
            name: "trail".into(),
            object_id: 7,
            parent_id: -1,
            flags: 0,
            node_tracks: Vec::new(),
            height_above: 10.0,
            height_below: 5.0,
            alpha: 0.8,
            colour: [0.2, 0.5, 0.9],
            edge_lifetime: 0.5,
            texture_slot: 0,
            edges_per_second: 20,
            texture_rows: 1,
            texture_cols: 1,
            material_id: 0,
            gravity: 100.0,
            tracks: Vec::new(),
        }
    }

    fn scalar_track(magic: [u8; 4], keys: &[(u32, f32)]) -> KeyTrack {
        let mut raw = Vec::with_capacity(keys.len() * 8);
        for &(frame, val) in keys {
            raw.extend_from_slice(&frame.to_le_bytes());
            raw.extend_from_slice(&val.to_le_bytes());
        }
        KeyTrack {
            magic,
            count: keys.len() as u32,
            interpolation: Interpolation::None,
            global_seq_id: NO_ID,
            width: 1,
            stride: 8,
            raw,
        }
    }

    #[test]
    fn ribbon_emits_strip_applies_gravity_and_expires_old_edges() {
        let plan = Plan::checked(
            &[synthetic_ribbon()],
            1,
            &[],
            "synthetic.mdx",
            Limits {
                tick: Duration::from_millis(50),
                ..Limits::default()
            },
            BladeAxis::LocalY,
        )
        .unwrap();
        let mut sim = Simulation::new(plan);
        sim.advance(
            Duration::from_millis(50),
            0,
            0,
            &[(translated(0.0, 0.0, 10.0), [0.0; 3])],
        )
        .unwrap();
        assert_eq!(sim.live_edges(0), 1);
        assert!(sim.build_mesh(0).unwrap().indices.is_empty());

        sim.advance(
            Duration::from_millis(50),
            50,
            50,
            &[(translated(20.0, 0.0, 10.0), [0.0; 3])],
        )
        .unwrap();
        assert_eq!(sim.live_edges(0), 2);
        let mesh = sim.build_mesh(0).unwrap();
        assert_eq!(mesh.positions.len(), 4);
        assert_eq!(mesh.indices, vec![0, 1, 2, 2, 1, 3]);
        // Newest edge is at x=20 with zero age/gravity drop; older edge at x=0 drops by 0.5*100*0.05^2.
        assert_eq!(mesh.positions[0], [20.0, 10.0, 10.0]);
        assert_eq!(mesh.positions[1], [20.0, -5.0, 10.0]);
        let expected_drop = 0.5 * 100.0 * 0.05 * 0.05;
        assert!((mesh.positions[2][2] - (10.0 - expected_drop)).abs() < 1e-5);
        assert!((mesh.uvs[0][0] - 0.0).abs() < 1e-6);
        assert!((mesh.uvs[2][0] - 0.1).abs() < 1e-5);
        assert!((mesh.colors[0][3] - 0.8).abs() < 1e-6);
        assert!((mesh.colors[2][3] - 0.72).abs() < 1e-5);

        // Hide emitter via advancing past lifetime without new edges.
        let mut hidden = synthetic_ribbon();
        hidden.tracks.push(scalar_track(*b"KRVS", &[(0, 0.0)]));
        let plan = Plan::checked(
            &[hidden],
            1,
            &[],
            "hidden.mdx",
            Limits {
                tick: Duration::from_millis(100),
                ..Limits::default()
            },
            BladeAxis::LocalY,
        )
        .unwrap();
        let mut sim = Simulation::new(plan);
        sim.advance(Duration::from_millis(100), 0, 0, &[(identity(), [0.0; 3])])
            .unwrap();
        assert_eq!(sim.live_edges(0), 0);
    }

    #[test]
    fn ribbon_rejects_bad_material_rates_and_nonfinite_scalars() {
        let mut bad_mat = synthetic_ribbon();
        bad_mat.material_id = 2;
        assert!(
            Plan::checked(
                &[bad_mat],
                1,
                &[],
                "bad.mdx",
                Limits::default(),
                BladeAxis::LocalY
            )
            .is_err()
        );

        let mut bad_rate = synthetic_ribbon();
        bad_rate.edges_per_second = 0;
        assert!(
            Plan::checked(
                &[bad_rate],
                1,
                &[],
                "bad.mdx",
                Limits::default(),
                BladeAxis::LocalY
            )
            .is_err()
        );

        let mut bad_life = synthetic_ribbon();
        bad_life.edge_lifetime = f32::NAN;
        assert!(
            Plan::checked(
                &[bad_life],
                1,
                &[],
                "bad.mdx",
                Limits::default(),
                BladeAxis::LocalY
            )
            .is_err()
        );
    }

    #[test]
    fn ribbon_clamps_long_stall_delta_and_expires_stale_edges() {
        let plan = Plan::checked(
            &[synthetic_ribbon()],
            1,
            &[],
            "stall.mdx",
            Limits {
                tick: Duration::from_millis(50),
                max_ticks: 4,
                ..Limits::default()
            },
            BladeAxis::LocalY,
        )
        .unwrap();
        let mut sim = Simulation::new(plan);
        sim.advance(
            Duration::from_millis(50),
            0,
            0,
            &[(translated(0.0, 0.0, 10.0), [0.0; 3])],
        )
        .unwrap();
        assert_eq!(sim.live_edges(0), 1);

        // Long stall (2s >> 4 * 50ms): expires the stale edge and steps only max_ticks.
        sim.advance(
            Duration::from_millis(2_000),
            2_000,
            2_000,
            &[(translated(100.0, 0.0, 10.0), [0.0; 3])],
        )
        .unwrap();
        assert_eq!(sim.live_edges(0), 4);
        let mesh = sim.build_mesh(0).unwrap();
        assert!((mesh.positions[0][0] - 100.0).abs() < 1e-5);
    }
}

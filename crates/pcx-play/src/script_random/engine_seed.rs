//! Source-bound engine seed accumulation, 24-row race resolution, and `CAbilityWander` delay rules.
//!
//! Every mask, rotation count, fixed-seed immediate, race mapping table, and wander duration bound
//! is derived from reviewed executable windows rather than hard-coded constants.
use super::real;
use crate::camera_margins::SourceWindow;
use crate::neutral_player::{NeutralError, RuleInputBudget, Sha256Digest, sha256};
use crate::neutral_rule_input::Pe;
use crate::scripts::AssetIdentity;
use std::sync::Arc;

#[derive(Debug, thiserror::Error)]
#[error("engine random rules {source_context}: {problem}")]
pub struct Error {
    pub source_context: String,
    pub problem: Problem,
}

#[derive(Debug, thiserror::Error)]
pub enum Problem {
    #[error("input or selection budget exceeded")]
    Budget,
    #[error("missing identity or incorrect complete-image fingerprint")]
    Identity,
    #[error("invalid selected image window: {0}")]
    Image(#[source] NeutralError),
    #[error("selected windows overlap or are misaligned")]
    Ambiguous,
    #[error("selected engine seed accumulator window does not match the reviewed shape")]
    Accumulator,
    #[error("selected engine seed branch window does not match the reviewed shape")]
    SeedBranch,
    #[error("selected secondary wrapper window does not match the reviewed shape")]
    SecondaryWrapper,
    #[error("selected race-resolution window does not match the reviewed shape")]
    RaceResolution,
    #[error("selected wander delay window does not match the reviewed shape")]
    WanderDelay,
    #[error("selected attack init-scan window does not match the reviewed shape")]
    AttackInitScan,
    #[error("selected ChooseRandomItemEx window does not match the reviewed shape")]
    ChooseRandomItem,
}

struct Cursor<'a> {
    bytes: &'a [u8],
    at: usize,
    base: u32,
}

impl<'a> Cursor<'a> {
    fn done(self) -> bool {
        self.at == self.bytes.len()
    }
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.at.checked_add(n)?;
        let out = self.bytes.get(self.at..end)?;
        self.at = end;
        Some(out)
    }
    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    fn i8(&mut self) -> Option<i8> {
        Some(i8::from_le_bytes([self.u8()?]))
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn i32(&mut self) -> Option<i32> {
        Some(i32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn expect(&mut self, prefix: &[u8]) -> Option<()> {
        self.bytes.get(self.at..)?.starts_with(prefix).then(|| {
            self.at += prefix.len();
        })
    }
    fn va(&self) -> u32 {
        self.base.wrapping_add(self.at as u32)
    }
    fn rel32(&mut self) -> Option<u32> {
        let next = self.va().wrapping_add(4);
        let rel = self.i32()?;
        Some(next.wrapping_add(rel as u32))
    }
    fn call(&mut self) -> Option<u32> {
        self.expect(&[0xe8])?;
        self.rel32()
    }
}

fn charge(selected: &mut usize, bytes: usize, limit: usize) -> bool {
    match selected.checked_add(bytes) {
        Some(next) if next <= limit => {
            *selected = next;
            true
        }
        _ => false,
    }
}

fn overlap(windows: &[&SourceWindow]) -> bool {
    let mut spans = Vec::new();
    for window in windows {
        let Some(end) = window.va.checked_add(window.len) else {
            return true;
        };
        spans.push((window.va, end));
    }
    spans.sort_by_key(|span| span.0);
    spans.windows(2).any(|pair| pair[0].1 > pair[1].0)
}

fn check_identity(
    image: &[u8],
    origin: &AssetIdentity,
    image_sha256: &Sha256Digest,
) -> Result<(), Problem> {
    if [&origin.edition, &origin.version, &origin.source]
        .iter()
        .any(|text| text.trim().is_empty())
        || &sha256(image) != image_sha256
    {
        return Err(Problem::Identity);
    }
    Ok(())
}

/// Reviewed code windows for the host engine seed accumulator and Fixed Random Seed branch.
#[derive(Clone, Debug)]
pub struct EngineSeedBinding {
    pub origin: AssetIdentity,
    pub image_sha256: Sha256Digest,
    pub accumulator_mix: SourceWindow,
    pub seed_branch: SourceWindow,
    pub secondary_wrapper: SourceWindow,
}

/// Parameters derived from the reviewed engine seed initialization windows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineSeedPolicy {
    origin: AssetIdentity,
    image_sha256: Sha256Digest,
    rotate_bits: u32,
    fixed_seed_flag: u32,
    fixed_seed: u32,
    primary_state_va: u32,
    seed_helper_va: u32,
    secondary_init_va: u32,
}

fn accumulator_mix_shape(bytes: &[u8], base: u32) -> Option<(i32, u32)> {
    let mut c = Cursor { bytes, at: 0, base };
    c.expect(&[0x8b, 0x85])?;
    let _word_slot = c.i32()?;
    c.expect(&[0x33, 0x85])?;
    let acc_slot = c.i32()?;
    c.expect(&[0xc1, 0xc0])?;
    let rotate = u32::from(c.u8()?);
    c.expect(&[0x89, 0x85])?;
    let acc_slot_out = c.i32()?;
    (c.done() && acc_slot == acc_slot_out && (1..32).contains(&rotate))
        .then_some((acc_slot, rotate))
}

fn seed_branch_shape(bytes: &[u8], base: u32) -> Option<(u32, u32, u32, i32, u32, u32)> {
    let mut c = Cursor { bytes, at: 0, base };
    c.expect(&[0x8b, 0x41, 0x30, 0x8b, 0x0d])?;
    let primary_state_va = c.u32()?;
    c.expect(&[0xf7, 0x40, 0x38])?;
    let fixed_seed_flag = c.u32()?;
    c.expect(&[0x76, 0x11, 0x68])?;
    let fixed_primary = c.u32()?;
    let seed_call_fixed = c.call()?;
    c.expect(&[0x68])?;
    let fixed_secondary = c.u32()?;
    c.expect(&[0xeb, 0x0d, 0x8b, 0xb5])?;
    let acc_slot = c.i32()?;
    c.expect(&[0x56])?;
    let seed_call_acc = c.call()?;
    c.expect(&[0x56])?;
    let secondary_wrapper_call = c.call()?;
    (c.done()
        && fixed_seed_flag != 0
        && fixed_primary == fixed_secondary
        && seed_call_fixed == seed_call_acc)
        .then_some((
            primary_state_va,
            fixed_seed_flag,
            fixed_primary,
            acc_slot,
            seed_call_fixed,
            secondary_wrapper_call,
        ))
}

fn secondary_wrapper_shape(bytes: &[u8], base: u32) -> Option<u32> {
    let mut c = Cursor { bytes, at: 0, base };
    c.expect(&[0x55, 0x8b, 0xec, 0xff, 0x75, 0x08])?;
    let secondary_init_va = c.call()?;
    c.expect(&[0x83, 0xc4, 0x04, 0x5d, 0xe9])?;
    let _tail = c.rel32()?;
    c.done().then_some(secondary_init_va)
}

impl EngineSeedPolicy {
    pub fn read(
        image: &[u8],
        binding: EngineSeedBinding,
        budget: RuleInputBudget,
    ) -> Result<Self, Error> {
        let fail = |problem| Error {
            source_context: binding.origin.source.clone(),
            problem,
        };
        if image.len() > budget.image_bytes || budget.profile_bytes == 0 || budget.sections == 0 {
            return Err(fail(Problem::Budget));
        }
        let windows = [
            &binding.accumulator_mix,
            &binding.seed_branch,
            &binding.secondary_wrapper,
        ];
        let mut selected = 0usize;
        for window in windows {
            if window.len == 0 || !charge(&mut selected, window.len as usize, budget.profile_bytes)
            {
                return Err(fail(Problem::Budget));
            }
        }
        check_identity(image, &binding.origin, &binding.image_sha256).map_err(fail)?;
        if overlap(&windows) {
            return Err(fail(Problem::Ambiguous));
        }
        let pe = Pe::parse(image, budget).map_err(|error| fail(Problem::Image(error)))?;
        let open = |window: &SourceWindow| {
            pe.window(window, true)
                .map_err(|error| fail(Problem::Image(error)))
        };
        let acc_bytes = open(&binding.accumulator_mix)?;
        let branch_bytes = open(&binding.seed_branch)?;
        let wrapper_bytes = open(&binding.secondary_wrapper)?;

        let (acc_slot, rotate_bits) = accumulator_mix_shape(acc_bytes, binding.accumulator_mix.va)
            .ok_or_else(|| fail(Problem::Accumulator))?;
        let (
            primary_state_va,
            fixed_seed_flag,
            fixed_seed,
            branch_acc_slot,
            seed_helper_va,
            wrapper_target,
        ) = seed_branch_shape(branch_bytes, binding.seed_branch.va)
            .ok_or_else(|| fail(Problem::SeedBranch))?;
        if branch_acc_slot != acc_slot || wrapper_target != binding.secondary_wrapper.va {
            return Err(fail(Problem::SeedBranch));
        }
        let secondary_init_va =
            secondary_wrapper_shape(wrapper_bytes, binding.secondary_wrapper.va)
                .ok_or_else(|| fail(Problem::SecondaryWrapper))?;
        Ok(Self {
            origin: binding.origin,
            image_sha256: binding.image_sha256,
            rotate_bits,
            fixed_seed_flag,
            fixed_seed,
            primary_state_va,
            seed_helper_va,
            secondary_init_va,
        })
    }

    pub fn origin(&self) -> &AssetIdentity {
        &self.origin
    }
    pub fn image_sha256(&self) -> &Sha256Digest {
        &self.image_sha256
    }
    pub fn rotate_bits(&self) -> u32 {
        self.rotate_bits
    }
    pub fn fixed_seed_flag(&self) -> u32 {
        self.fixed_seed_flag
    }
    pub fn fixed_seed(&self) -> u32 {
        self.fixed_seed
    }
    pub fn primary_state_va(&self) -> u32 {
        self.primary_state_va
    }
    pub fn seed_helper_va(&self) -> u32 {
        self.seed_helper_va
    }
    pub fn secondary_init_va(&self) -> u32 {
        self.secondary_init_va
    }

    /// Combines per-slot network/client seed words in slot order:
    /// `acc = (acc ^ word).rotate_left(rotate_bits)`.
    pub fn accumulate_slots(&self, slot_words: &[u32]) -> u32 {
        slot_words.iter().fold(0u32, |acc, &word| {
            (acc ^ word).rotate_left(self.rotate_bits)
        })
    }

    /// Selects the raw initial engine seed word for `engine_seeded`:
    /// returns the fixed seed when `map_flags & fixed_seed_flag != 0`, otherwise
    /// the slot-accumulated word.
    pub fn select_seed(&self, map_flags: u32, slot_words: &[u32]) -> u32 {
        if map_flags & self.fixed_seed_flag != 0 {
            self.fixed_seed
        } else {
            self.accumulate_slots(slot_words)
        }
    }

    #[cfg(any(test, feature = "test-fixtures"))]
    pub fn fixture() -> Self {
        Self {
            origin: AssetIdentity {
                edition: "synthetic".into(),
                version: "fixture".into(),
                source: "self-authored engine seed".into(),
            },
            image_sha256: [0; 32],
            rotate_bits: 3,
            fixed_seed_flag: 0x8000,
            fixed_seed: 0x1234_5678,
            primary_state_va: 0,
            seed_helper_va: 0,
            secondary_init_va: 0,
        }
    }
}

/// Reviewed code windows for the 24-row startup player race-resolution loop and reset default.
#[derive(Clone, Debug)]
pub struct RaceResolutionBinding {
    pub origin: AssetIdentity,
    pub image_sha256: Sha256Digest,
    pub race_resolution: SourceWindow,
    pub player_reset: SourceWindow,
}

/// Parameters derived from the reviewed race-resolution loop, reset default, and static preference table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RaceResolutionPolicy {
    origin: AssetIdentity,
    image_sha256: Sha256Digest,
    slot_count: u32,
    default_race_pref: u32,
    user_selectable_mask: u32,
    forced_race_pref: u32,
    random_pref_mask: u32,
    random_race_count: u32,
    primary_state_va: u32,
    draw_helper_va: u32,
    fixed_table: Vec<(u32, u32)>,
    min_valid_race: u32,
    max_valid_race_exclusive: u32,
}

struct RaceShape {
    pref_offset: u32,
    slot_count: u32,
    user_selectable_mask: u32,
    forced_race_pref: u32,
    random_pref_mask: u32,
    random_race_count: u32,
    primary_state_va: u32,
    draw_helper_va: u32,
    table_va: u32,
    table_entries: usize,
    min_valid_race: u32,
    max_valid_race_exclusive: u32,
}

fn player_reset_race_pref_shape(bytes: &[u8], base: u32) -> Option<(u32, u32)> {
    let mut c = Cursor { bytes, at: 0, base };
    c.expect(&[0xc7, 0x86])?;
    let pref_offset = c.u32()?;
    let default_pref = c.u32()?;
    c.done().then_some((pref_offset, default_pref))
}

fn race_resolution_shape(bytes: &[u8], base: u32) -> Option<RaceShape> {
    let mut c = Cursor { bytes, at: 0, base };
    c.expect(&[0x8b, 0x86])?;
    let pref_off1 = c.u32()?;
    c.expect(&[0x83, 0xe0])?;
    let user_sel = u32::try_from(c.i8()?).ok()?;
    c.expect(&[0x83, 0xc8])?;
    let forced_race = u32::try_from(c.i8()?).ok()?;
    c.expect(&[0x89, 0x86])?;
    let pref_off2 = c.u32()?;
    c.expect(&[0x8b, 0x8e])?;
    let pref_off3 = c.u32()?;
    c.expect(&[0x83, 0xe1])?;
    let strip_imm = c.i8()?;
    c.expect(&[0xf6, 0xc1])?;
    let random_pref = u32::from(c.u8()?);
    c.expect(&[0x74, 0x1e, 0xff, 0x35])?;
    let primary_state_va = c.u32()?;
    let draw_helper_va = c.call()?;
    c.expect(&[0xb9])?;
    let random_race_count = c.u32()?;
    c.expect(&[0x83, 0xc4, 0x04, 0xf7, 0xe1, 0x42, 0x89, 0x96])?;
    let resolved_off1 = c.u32()?;
    c.expect(&[0xeb, 0x22, 0x33, 0xc0, 0x66, 0x90, 0x39, 0x0c, 0xc5])?;
    let table_pref_va = c.u32()?;
    c.expect(&[0x74, 0x08, 0x40, 0x83, 0xf8])?;
    let table_entries = usize::from(c.u8()?);
    c.expect(&[0x72, 0xf1, 0xeb, 0x0d, 0x8b, 0x04, 0xc5])?;
    let table_race_va = c.u32()?;
    c.expect(&[0x89, 0x86])?;
    let resolved_off2 = c.u32()?;
    c.expect(&[0x8b, 0x86])?;
    let resolved_off3 = c.u32()?;
    c.expect(&[0x83, 0xf8])?;
    let min_valid_race = u32::from(c.u8()?);
    c.expect(&[0x72, 0x20, 0x83, 0xf8])?;
    let max_valid_race_exclusive = u32::from(c.u8()?);
    c.expect(&[0x73, 0x1b, 0x47, 0x83, 0xc3, 0x04, 0x83, 0xff])?;
    let slot_count = u32::from(c.u8()?);

    let expected_strip = !(user_sel as u8) as i8;
    (c.done()
        && pref_off1 == pref_off2
        && pref_off1 == pref_off3
        && resolved_off1 == resolved_off2
        && resolved_off1 == resolved_off3
        && strip_imm == expected_strip
        && slot_count != 0
        && random_pref != 0
        && random_race_count != 0
        && table_entries != 0
        && table_pref_va.checked_add(4) == Some(table_race_va)
        && min_valid_race < max_valid_race_exclusive)
        .then_some(RaceShape {
            pref_offset: pref_off1,
            slot_count,
            user_selectable_mask: user_sel,
            forced_race_pref: forced_race,
            random_pref_mask: random_pref,
            random_race_count,
            primary_state_va,
            draw_helper_va,
            table_va: table_pref_va,
            table_entries,
            min_valid_race,
            max_valid_race_exclusive,
        })
}

impl RaceResolutionPolicy {
    pub fn read(
        image: &[u8],
        binding: RaceResolutionBinding,
        budget: RuleInputBudget,
    ) -> Result<Self, Error> {
        let fail = |problem| Error {
            source_context: binding.origin.source.clone(),
            problem,
        };
        if image.len() > budget.image_bytes || budget.profile_bytes == 0 || budget.sections == 0 {
            return Err(fail(Problem::Budget));
        }
        let windows = [&binding.race_resolution, &binding.player_reset];
        let mut selected = 0usize;
        for window in windows {
            if window.len == 0 || !charge(&mut selected, window.len as usize, budget.profile_bytes)
            {
                return Err(fail(Problem::Budget));
            }
        }
        check_identity(image, &binding.origin, &binding.image_sha256).map_err(fail)?;
        if overlap(&windows) {
            return Err(fail(Problem::Ambiguous));
        }
        let pe = Pe::parse(image, budget).map_err(|error| fail(Problem::Image(error)))?;
        let bytes = pe
            .window(&binding.race_resolution, true)
            .map_err(|error| fail(Problem::Image(error)))?;
        let reset_bytes = pe
            .window(&binding.player_reset, true)
            .map_err(|error| fail(Problem::Image(error)))?;
        let shape = race_resolution_shape(bytes, binding.race_resolution.va)
            .ok_or_else(|| fail(Problem::RaceResolution))?;
        let (reset_offset, default_race_pref) =
            player_reset_race_pref_shape(reset_bytes, binding.player_reset.va)
                .ok_or_else(|| fail(Problem::RaceResolution))?;
        if reset_offset != shape.pref_offset {
            return Err(fail(Problem::RaceResolution));
        }

        let table_bytes_len = shape
            .table_entries
            .checked_mul(8)
            .ok_or_else(|| fail(Problem::Budget))?;
        if !charge(&mut selected, table_bytes_len, budget.profile_bytes) {
            return Err(fail(Problem::Budget));
        }
        let raw_table = pe
            .read_from(shape.table_va, false)
            .map_err(|error| fail(Problem::Image(error)))?
            .get(..table_bytes_len)
            .ok_or_else(|| fail(Problem::RaceResolution))?;
        let mut fixed_table = Vec::new();
        fixed_table
            .try_reserve_exact(shape.table_entries)
            .map_err(|_| fail(Problem::Budget))?;
        for pair in raw_table.as_chunks::<8>().0 {
            let pref = u32::from_le_bytes(pair[..4].try_into().unwrap());
            let race = u32::from_le_bytes(pair[4..].try_into().unwrap());
            fixed_table.push((pref, race));
        }

        Ok(Self {
            origin: binding.origin,
            image_sha256: binding.image_sha256,
            slot_count: shape.slot_count,
            default_race_pref,
            user_selectable_mask: shape.user_selectable_mask,
            forced_race_pref: shape.forced_race_pref,
            random_pref_mask: shape.random_pref_mask,
            random_race_count: shape.random_race_count,
            primary_state_va: shape.primary_state_va,
            draw_helper_va: shape.draw_helper_va,
            fixed_table,
            min_valid_race: shape.min_valid_race,
            max_valid_race_exclusive: shape.max_valid_race_exclusive,
        })
    }

    pub fn origin(&self) -> &AssetIdentity {
        &self.origin
    }
    pub fn image_sha256(&self) -> &Sha256Digest {
        &self.image_sha256
    }
    pub fn slot_count(&self) -> u32 {
        self.slot_count
    }
    pub fn default_race_pref(&self) -> u32 {
        self.default_race_pref
    }
    pub fn user_selectable_mask(&self) -> u32 {
        self.user_selectable_mask
    }
    pub fn forced_race_pref(&self) -> u32 {
        self.forced_race_pref
    }
    pub fn random_pref_mask(&self) -> u32 {
        self.random_pref_mask
    }
    pub fn random_race_count(&self) -> u32 {
        self.random_race_count
    }
    pub fn primary_state_va(&self) -> u32 {
        self.primary_state_va
    }
    pub fn draw_helper_va(&self) -> u32 {
        self.draw_helper_va
    }
    pub fn fixed_table(&self) -> &[(u32, u32)] {
        &self.fixed_table
    }

    /// Evaluates one player slot's race preference:
    /// - When `force_default` is set, keeps `user_selectable_mask` and sets `forced_race_pref`.
    /// - Strips `user_selectable_mask`; if `random_pref_mask` is set, invokes `draw_index(random_race_count)`
    ///   and returns `index + 1` if within `[min_valid_race, max_valid_race_exclusive)`.
    /// - Otherwise looks up the stripped preference in `fixed_table` without drawing.
    pub fn resolve_slot<E>(
        &self,
        race_pref: u32,
        force_default: bool,
        draw_index: impl FnOnce(u32) -> Result<u32, E>,
    ) -> Result<Option<u32>, E> {
        let effective = if force_default {
            (race_pref & self.user_selectable_mask) | self.forced_race_pref
        } else {
            race_pref
        };
        let stripped = effective & !self.user_selectable_mask;
        let resolved = if stripped & self.random_pref_mask != 0 {
            draw_index(self.random_race_count)?.checked_add(1)
        } else {
            self.fixed_table
                .iter()
                .find_map(|&(pref, race)| (pref == stripped).then_some(race))
        };
        Ok(resolved
            .filter(|&race| (self.min_valid_race..self.max_valid_race_exclusive).contains(&race)))
    }

    #[cfg(any(test, feature = "test-fixtures"))]
    pub fn fixture() -> Self {
        Self {
            origin: AssetIdentity {
                edition: "synthetic".into(),
                version: "fixture".into(),
                source: "self-authored race resolution".into(),
            },
            image_sha256: [0; 32],
            slot_count: 24,
            default_race_pref: 0x60,
            user_selectable_mask: 0x40,
            forced_race_pref: 0x01,
            random_pref_mask: 0x20,
            random_race_count: 4,
            primary_state_va: 0,
            draw_helper_va: 0,
            fixed_table: vec![(1, 1), (2, 2), (4, 4), (8, 3), (16, 5)],
            min_valid_race: 1,
            max_valid_race_exclusive: 6,
        }
    }
}

/// Reviewed code windows for `CAbilityWander` duration draw, code getter, and bound initializers.
#[derive(Clone, Debug)]
pub struct WanderDelayBinding {
    pub origin: AssetIdentity,
    pub image_sha256: Sha256Digest,
    pub wander_duration: SourceWindow,
    pub high_init: SourceWindow,
    pub low_init: SourceWindow,
    pub code_getter: SourceWindow,
}

/// Parameters derived from `CAbilityWander`'s duration draw routine, code getter, and initializers.
#[derive(Clone, Debug, PartialEq)]
pub struct WanderDelayPolicy {
    origin: AssetIdentity,
    image_sha256: Sha256Digest,
    ability_alias: [u8; 4],
    low: f32,
    high: f32,
    min_delay: f32,
    skip_unit_flag: u32,
    primary_state_va: u32,
    sub_va: u32,
    range_draw_va: u32,
    add_va: u32,
    i32_to_real_va: u32,
}

fn fourcc_getter_shape(bytes: &[u8], base: u32) -> Option<[u8; 4]> {
    let mut c = Cursor { bytes, at: 0, base };
    c.expect(&[0xb8])?;
    let raw = c.u32()?.to_be_bytes();
    c.expect(&[0xc3])?;
    (c.done() && raw.iter().all(|b| b.is_ascii_graphic())).then_some(raw)
}

fn int_init_shape(bytes: &[u8], base: u32) -> Option<(i32, u32, u32)> {
    let mut c = Cursor { bytes, at: 0, base };
    c.expect(&[0x6a])?;
    let imm = i32::from(c.i8()?);
    c.expect(&[0x68])?;
    let slot_va = c.u32()?;
    let convert_va = c.call()?;
    c.expect(&[0x83, 0xc4, 0x08, 0xc3])?;
    (c.done() && slot_va != 0).then_some((imm, slot_va, convert_va))
}

struct WanderShape {
    skip_unit_flag: u32,
    min_delay_va: u32,
    low_slot_va: u32,
    high_slot_va: u32,
    primary_state_va: u32,
    sub_va: u32,
    range_draw_va: u32,
    add_va: u32,
}

fn wander_duration_shape(bytes: &[u8], base: u32) -> Option<WanderShape> {
    let mut c = Cursor { bytes, at: 0, base };
    c.expect(&[
        0x55, 0x8b, 0xec, 0x8b, 0x41, 0x30, 0x83, 0xec, 0x10, 0x85, 0xc0, 0x75, 0x05,
    ])?;
    let _resolve_unit = c.call()?;
    c.expect(&[0xf7, 0x80, 0x64, 0x01, 0x00, 0x00])?;
    let skip_unit_flag = c.u32()?;
    c.expect(&[
        0x74, 0x1a, 0x83, 0xb8, 0x0c, 0x04, 0x00, 0x00, 0x00, 0x7f, 0x11, 0x8b, 0x45, 0x08, 0x8b,
        0x0d,
    ])?;
    let min_delay_va = c.u32()?;
    c.expect(&[0x89, 0x08, 0x8b, 0xe5, 0x5d, 0xc2, 0x04, 0x00, 0xa1])?;
    let low_slot_va = c.u32()?;
    c.expect(&[0xff, 0x35])?;
    let primary_state_va = c.u32()?;
    c.expect(&[0x89, 0x45, 0xf0, 0xa1])?;
    let high_slot_va = c.u32()?;
    c.expect(&[
        0x89, 0x45, 0xf4, 0x8d, 0x45, 0xf0, 0x50, 0x8d, 0x45, 0xf4, 0x50, 0x8d, 0x45, 0xfc, 0x50,
    ])?;
    let sub_va = c.call()?;
    c.expect(&[
        0x83, 0xc4, 0x0c, 0x8d, 0x4d, 0xf0, 0x50, 0x8d, 0x45, 0xf8, 0x50,
    ])?;
    let range_draw_va = c.call()?;
    c.expect(&[0x50, 0x8d, 0x45, 0xf0, 0x50, 0xff, 0x75, 0x08])?;
    let add_va = c.call()?;
    c.expect(&[
        0x8b, 0x45, 0x08, 0x83, 0xc4, 0x0c, 0x8b, 0xe5, 0x5d, 0xc2, 0x04, 0x00,
    ])?;
    (c.done() && skip_unit_flag != 0).then_some(WanderShape {
        skip_unit_flag,
        min_delay_va,
        low_slot_va,
        high_slot_va,
        primary_state_va,
        sub_va,
        range_draw_va,
        add_va,
    })
}

impl WanderDelayPolicy {
    pub fn read(
        image: &[u8],
        binding: WanderDelayBinding,
        budget: RuleInputBudget,
    ) -> Result<Self, Error> {
        let fail = |problem| Error {
            source_context: binding.origin.source.clone(),
            problem,
        };
        if image.len() > budget.image_bytes || budget.profile_bytes == 0 || budget.sections == 0 {
            return Err(fail(Problem::Budget));
        }
        let windows = [
            &binding.wander_duration,
            &binding.high_init,
            &binding.low_init,
            &binding.code_getter,
        ];
        let mut selected = 0usize;
        for window in windows {
            if window.len == 0 || !charge(&mut selected, window.len as usize, budget.profile_bytes)
            {
                return Err(fail(Problem::Budget));
            }
        }
        check_identity(image, &binding.origin, &binding.image_sha256).map_err(fail)?;
        if overlap(&windows) {
            return Err(fail(Problem::Ambiguous));
        }
        let pe = Pe::parse(image, budget).map_err(|error| fail(Problem::Image(error)))?;
        let open = |window: &SourceWindow| {
            pe.window(window, true)
                .map_err(|error| fail(Problem::Image(error)))
        };
        let dur_bytes = open(&binding.wander_duration)?;
        let hi_bytes = open(&binding.high_init)?;
        let lo_bytes = open(&binding.low_init)?;
        let getter_bytes = open(&binding.code_getter)?;

        let ability_alias = fourcc_getter_shape(getter_bytes, binding.code_getter.va)
            .ok_or_else(|| fail(Problem::WanderDelay))?;
        let (hi_int, hi_slot, hi_conv) = int_init_shape(hi_bytes, binding.high_init.va)
            .ok_or_else(|| fail(Problem::WanderDelay))?;
        let (lo_int, lo_slot, lo_conv) = int_init_shape(lo_bytes, binding.low_init.va)
            .ok_or_else(|| fail(Problem::WanderDelay))?;
        if hi_conv != lo_conv {
            return Err(fail(Problem::WanderDelay));
        }
        let shape = wander_duration_shape(dur_bytes, binding.wander_duration.va)
            .ok_or_else(|| fail(Problem::WanderDelay))?;
        if shape.low_slot_va != lo_slot || shape.high_slot_va != hi_slot {
            return Err(fail(Problem::WanderDelay));
        }
        if !charge(&mut selected, 4, budget.profile_bytes) {
            return Err(fail(Problem::Budget));
        }
        let min_delay_bytes = pe
            .read_from(shape.min_delay_va, false)
            .map_err(|error| fail(Problem::Image(error)))?
            .get(..4)
            .ok_or_else(|| fail(Problem::WanderDelay))?;
        let min_delay_bits = u32::from_le_bytes(min_delay_bytes.try_into().unwrap());
        real::from_f32(f32::from_bits(min_delay_bits)).map_err(|_| fail(Problem::WanderDelay))?;
        let min_delay = f32::from_bits(min_delay_bits);
        let low = f32::from_bits(real::from_i32(lo_int).map_err(|_| fail(Problem::WanderDelay))?);
        let high = f32::from_bits(real::from_i32(hi_int).map_err(|_| fail(Problem::WanderDelay))?);
        if min_delay <= 0.0 || !low.is_finite() || !high.is_finite() || high < low {
            return Err(fail(Problem::WanderDelay));
        }

        Ok(Self {
            origin: binding.origin,
            image_sha256: binding.image_sha256,
            ability_alias,
            low,
            high,
            min_delay,
            skip_unit_flag: shape.skip_unit_flag,
            primary_state_va: shape.primary_state_va,
            sub_va: shape.sub_va,
            range_draw_va: shape.range_draw_va,
            add_va: shape.add_va,
            i32_to_real_va: hi_conv,
        })
    }

    pub fn origin(&self) -> &AssetIdentity {
        &self.origin
    }
    pub fn image_sha256(&self) -> &Sha256Digest {
        &self.image_sha256
    }
    pub fn ability_alias(&self) -> [u8; 4] {
        self.ability_alias
    }
    pub fn ability_alias_str(&self) -> &str {
        std::str::from_utf8(&self.ability_alias).expect("verified ASCII graphic FourCC")
    }
    pub fn low(&self) -> f32 {
        self.low
    }
    pub fn high(&self) -> f32 {
        self.high
    }
    pub fn min_delay(&self) -> f32 {
        self.min_delay
    }
    pub fn skip_unit_flag(&self) -> u32 {
        self.skip_unit_flag
    }
    pub fn primary_state_va(&self) -> u32 {
        self.primary_state_va
    }
    pub fn sub_va(&self) -> u32 {
        self.sub_va
    }
    pub fn range_draw_va(&self) -> u32 {
        self.range_draw_va
    }
    pub fn add_va(&self) -> u32 {
        self.add_va
    }
    pub fn i32_to_real_va(&self) -> u32 {
        self.i32_to_real_va
    }

    /// Clamps a drawn duration against `min_delay` (`comiss min_delay, dur; cmova`).
    pub fn clamp_delay(&self, drawn: f32) -> f32 {
        if self.min_delay > drawn {
            self.min_delay
        } else {
            drawn
        }
    }

    #[cfg(any(test, feature = "test-fixtures"))]
    pub fn fixture() -> Self {
        Self {
            origin: AssetIdentity {
                edition: "synthetic".into(),
                version: "fixture".into(),
                source: "self-authored wander delay".into(),
            },
            image_sha256: [0; 32],
            ability_alias: *b"Awan",
            low: 5.0,
            high: 10.0,
            min_delay: 0.01,
            skip_unit_flag: 0x2000_0000,
            primary_state_va: 0,
            sub_va: 0,
            range_draw_va: 0,
            add_va: 0,
            i32_to_real_va: 0,
        }
    }
}

/// Reviewed code windows for `CAbilityAttack` initial scan secondary-RNG draw and cadences.
#[derive(Clone, Debug)]
pub struct AttackInitScanBinding {
    pub origin: AssetIdentity,
    pub image_sha256: Sha256Digest,
    pub init_scan: SourceWindow,
    pub idle_cadence_init: SourceWindow,
    pub target_cadence_init: SourceWindow,
}

/// Parameters derived from `CAbilityAttack::vtable[+0x310]` initial `0xd01c1` scan draw.
#[derive(Clone, Debug, PartialEq)]
pub struct AttackInitScanPolicy {
    origin: AssetIdentity,
    image_sha256: Sha256Digest,
    channel: usize,
    idle_numerator: i32,
    idle_denominator: i32,
    target_cadence: f32,
    secondary_real_va: u32,
    mul_va: u32,
    divide_va: u32,
    i32_to_real_va: u32,
}

struct AttackInitScanShape {
    idle_slot_va: u32,
    target_slot_va: u32,
    channel: usize,
    secondary_real_va: u32,
    mul_va: u32,
}

fn attack_init_scan_shape(bytes: &[u8], base: u32) -> Option<AttackInitScanShape> {
    let mut c = Cursor { bytes, at: 0, base };
    c.expect(&[0x8b, 0x47, 0x74, 0x23, 0x47, 0x70, 0x8b, 0x0d])?;
    let idle_slot_va = c.u32()?;
    c.expect(&[0x83, 0xf8, 0xff, 0x8d, 0x45, 0x08, 0x0f, 0x45, 0x0d])?;
    let target_slot_va = c.u32()?;
    c.expect(&[0x6a])?;
    let channel = usize::try_from(c.i8()?).ok()?;
    c.expect(&[0x50, 0x89, 0x4d, 0x0c])?;
    let secondary_real_va = c.call()?;
    c.expect(&[0x50, 0x8d, 0x45, 0x0c, 0x50, 0x8d, 0x45, 0xfc, 0x50])?;
    let mul_va = c.call()?;
    c.expect(&[0x83, 0xc4, 0x20])?;
    c.done().then_some(AttackInitScanShape {
        idle_slot_va,
        target_slot_va,
        channel,
        secondary_real_va,
        mul_va,
    })
}

fn ratio_init_shape(bytes: &[u8], base: u32) -> Option<(i32, i32, u32, u32, u32)> {
    let mut c = Cursor { bytes, at: 0, base };
    c.expect(&[0x55, 0x8b, 0xec, 0x83, 0xec, 0x08, 0x8d, 0x45, 0xfc, 0x6a])?;
    let denom = i32::from(c.i8()?);
    c.expect(&[0x50])?;
    let conv1 = c.call()?;
    c.expect(&[0x83, 0xc4, 0x08, 0x50, 0x8d, 0x45, 0xf8, 0x6a])?;
    let num = i32::from(c.i8()?);
    c.expect(&[0x50])?;
    let conv2 = c.call()?;
    c.expect(&[0x83, 0xc4, 0x08, 0x50, 0x68])?;
    let slot_va = c.u32()?;
    let divide_va = c.call()?;
    c.expect(&[0x83, 0xc4, 0x0c, 0x8b, 0xe5, 0x5d, 0xc3])?;
    (c.done() && conv1 == conv2 && num > 0 && denom > 0 && slot_va != 0)
        .then_some((num, denom, slot_va, conv1, divide_va))
}

impl AttackInitScanPolicy {
    pub fn read(
        image: &[u8],
        binding: AttackInitScanBinding,
        budget: RuleInputBudget,
    ) -> Result<Self, Error> {
        let fail = |problem| Error {
            source_context: binding.origin.source.clone(),
            problem,
        };
        if image.len() > budget.image_bytes || budget.profile_bytes == 0 || budget.sections == 0 {
            return Err(fail(Problem::Budget));
        }
        let windows = [
            &binding.init_scan,
            &binding.idle_cadence_init,
            &binding.target_cadence_init,
        ];
        let mut selected = 0usize;
        for window in windows {
            if window.len == 0 || !charge(&mut selected, window.len as usize, budget.profile_bytes)
            {
                return Err(fail(Problem::Budget));
            }
        }
        check_identity(image, &binding.origin, &binding.image_sha256).map_err(fail)?;
        if overlap(&windows) {
            return Err(fail(Problem::Ambiguous));
        }
        let pe = Pe::parse(image, budget).map_err(|error| fail(Problem::Image(error)))?;
        let open = |window: &SourceWindow| {
            pe.window(window, true)
                .map_err(|error| fail(Problem::Image(error)))
        };
        let scan_bytes = open(&binding.init_scan)?;
        let idle_bytes = open(&binding.idle_cadence_init)?;
        let tgt_bytes = open(&binding.target_cadence_init)?;

        let shape = attack_init_scan_shape(scan_bytes, binding.init_scan.va)
            .ok_or_else(|| fail(Problem::AttackInitScan))?;
        let (idle_numerator, idle_denominator, idle_slot, idle_conv, divide_va) =
            ratio_init_shape(idle_bytes, binding.idle_cadence_init.va)
                .ok_or_else(|| fail(Problem::AttackInitScan))?;
        let (tgt_int, tgt_slot, tgt_conv) =
            int_init_shape(tgt_bytes, binding.target_cadence_init.va)
                .ok_or_else(|| fail(Problem::AttackInitScan))?;
        if idle_slot != shape.idle_slot_va
            || tgt_slot != shape.target_slot_va
            || idle_conv != tgt_conv
            || tgt_int <= 0
        {
            return Err(fail(Problem::AttackInitScan));
        }
        let target_cadence =
            f32::from_bits(real::from_i32(tgt_int).map_err(|_| fail(Problem::AttackInitScan))?);
        Ok(Self {
            origin: binding.origin,
            image_sha256: binding.image_sha256,
            channel: shape.channel,
            idle_numerator,
            idle_denominator,
            target_cadence,
            secondary_real_va: shape.secondary_real_va,
            mul_va: shape.mul_va,
            divide_va,
            i32_to_real_va: idle_conv,
        })
    }

    pub fn origin(&self) -> &AssetIdentity {
        &self.origin
    }
    pub fn image_sha256(&self) -> &Sha256Digest {
        &self.image_sha256
    }
    pub fn channel(&self) -> usize {
        self.channel
    }
    pub fn idle_cadence_ratio(&self) -> (i32, i32) {
        (self.idle_numerator, self.idle_denominator)
    }
    pub fn target_cadence(&self) -> f32 {
        self.target_cadence
    }
    pub fn secondary_real_va(&self) -> u32 {
        self.secondary_real_va
    }
    pub fn mul_va(&self) -> u32 {
        self.mul_va
    }
    pub fn divide_va(&self) -> u32 {
        self.divide_va
    }
    pub fn i32_to_real_va(&self) -> u32 {
        self.i32_to_real_va
    }

    /// Evaluates the native `0xb1928e` initial scan delay (`cadence * draw`) using
    /// the admitted soft-float division helper (`0x9a02d0`) for the idle cadence ratio
    /// and soft-float multiply (`0x99ffe0`) against the secondary-channel draw.
    pub fn initial_scan_delay(
        &self,
        has_target: bool,
        draw: f32,
        numeric: &crate::script_numeric::NumericPolicy,
    ) -> Result<f32, real::MathError> {
        let cadence = if has_target {
            real::from_f32(self.target_cadence)?
        } else {
            let num = real::from_i32(self.idle_numerator)?;
            let den = real::from_i32(self.idle_denominator)?;
            numeric.division(num, den)?
        };
        let draw_bits = real::from_f32(draw)?;
        real::mul(cadence, draw_bits).map(f32::from_bits)
    }

    #[cfg(any(test, feature = "test-fixtures"))]
    pub fn fixture() -> Self {
        Self {
            origin: AssetIdentity {
                edition: "synthetic".into(),
                version: "fixture".into(),
                source: "self-authored attack init scan".into(),
            },
            image_sha256: [0; 32],
            channel: 2,
            idle_numerator: 1,
            idle_denominator: 2,
            target_cadence: 1.0,
            secondary_real_va: 0,
            mul_va: 0,
            divide_va: 0,
            i32_to_real_va: 0,
        }
    }
}

/// Reviewed code windows for `ChooseRandomItemEx` and its secondary-stream die draw.
#[derive(Clone, Debug)]
pub struct ChooseRandomItemBinding {
    pub origin: AssetIdentity,
    pub image_sha256: Sha256Digest,
    pub choose_ex_wrapper: SourceWindow,
    pub secondary_die_draw: SourceWindow,
}

/// Parameters derived from `ChooseRandomItemEx` (`0x48a7c0` → `0x6c4940` → `0x6c4b5d`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChooseRandomItemPolicy {
    origin: AssetIdentity,
    image_sha256: Sha256Digest,
    channel: usize,
    helper_va: u32,
    secondary_die_va: u32,
}

fn choose_ex_wrapper_shape(bytes: &[u8], base: u32) -> Option<u32> {
    let mut c = Cursor { bytes, at: 0, base };
    c.expect(&[
        0x55, 0x8b, 0xec, 0x6a, 0x00, 0x6a, 0x01, 0x6a, 0x00, 0xff, 0x75, 0x0c, 0xff, 0x75, 0x08,
    ])?;
    let helper_va = c.call()?;
    c.expect(&[0x83, 0xc4, 0x14, 0x5d, 0xc3])?;
    c.done().then_some(helper_va)
}

fn choose_die_draw_shape(bytes: &[u8], base: u32) -> Option<(usize, u32)> {
    let mut c = Cursor { bytes, at: 0, base };
    c.expect(&[0x52, 0x6a])?;
    let channel = usize::try_from(c.i8()?).ok()?;
    let secondary_die_va = c.call()?;
    c.done().then_some((channel, secondary_die_va))
}

impl ChooseRandomItemPolicy {
    pub fn read(
        image: &[u8],
        binding: ChooseRandomItemBinding,
        budget: RuleInputBudget,
    ) -> Result<Self, Error> {
        let fail = |problem| Error {
            source_context: binding.origin.source.clone(),
            problem,
        };
        if image.len() > budget.image_bytes || budget.profile_bytes == 0 || budget.sections == 0 {
            return Err(fail(Problem::Budget));
        }
        let windows = [&binding.choose_ex_wrapper, &binding.secondary_die_draw];
        let mut selected = 0usize;
        for window in windows {
            if window.len == 0 || !charge(&mut selected, window.len as usize, budget.profile_bytes)
            {
                return Err(fail(Problem::Budget));
            }
        }
        check_identity(image, &binding.origin, &binding.image_sha256).map_err(fail)?;
        if overlap(&windows) {
            return Err(fail(Problem::Ambiguous));
        }
        let pe = Pe::parse(image, budget).map_err(|error| fail(Problem::Image(error)))?;
        let wrapper_bytes = pe
            .window(&binding.choose_ex_wrapper, true)
            .map_err(|error| fail(Problem::Image(error)))?;
        let draw_bytes = pe
            .window(&binding.secondary_die_draw, true)
            .map_err(|error| fail(Problem::Image(error)))?;
        let helper_va = choose_ex_wrapper_shape(wrapper_bytes, binding.choose_ex_wrapper.va)
            .ok_or_else(|| fail(Problem::ChooseRandomItem))?;
        let (channel, secondary_die_va) =
            choose_die_draw_shape(draw_bytes, binding.secondary_die_draw.va)
                .ok_or_else(|| fail(Problem::ChooseRandomItem))?;
        if binding
            .secondary_die_draw
            .va
            .checked_sub(helper_va)
            .is_none_or(|delta| delta >= 0x1000)
        {
            return Err(fail(Problem::ChooseRandomItem));
        }
        Ok(Self {
            origin: binding.origin,
            image_sha256: binding.image_sha256,
            channel,
            helper_va,
            secondary_die_va,
        })
    }

    pub fn origin(&self) -> &AssetIdentity {
        &self.origin
    }
    pub fn image_sha256(&self) -> &Sha256Digest {
        &self.image_sha256
    }
    pub fn channel(&self) -> usize {
        self.channel
    }
    pub fn helper_va(&self) -> u32 {
        self.helper_va
    }
    pub fn secondary_die_va(&self) -> u32 {
        self.secondary_die_va
    }

    #[cfg(any(test, feature = "test-fixtures"))]
    pub fn fixture() -> Self {
        Self {
            origin: AssetIdentity {
                edition: "synthetic".into(),
                version: "fixture".into(),
                source: "self-authored choose random item".into(),
            },
            image_sha256: [0; 32],
            channel: 35,
            helper_va: 0,
            secondary_die_va: 0,
        }
    }
}

/// Complete bundle of source-bound startup RNG policies for campaign/map launch.
#[derive(Clone, Debug)]
pub struct StartupRandomPolicies {
    pub engine_seed: Arc<EngineSeedPolicy>,
    pub race_resolution: Arc<RaceResolutionPolicy>,
    pub wander_delay: Arc<WanderDelayPolicy>,
    pub attack_init_scan: Arc<AttackInitScanPolicy>,
    pub choose_random_item: Arc<ChooseRandomItemPolicy>,
}

impl StartupRandomPolicies {
    #[cfg(any(test, feature = "test-fixtures"))]
    pub fn fixture() -> Self {
        Self {
            engine_seed: Arc::new(EngineSeedPolicy::fixture()),
            race_resolution: Arc::new(RaceResolutionPolicy::fixture()),
            wander_delay: Arc::new(WanderDelayPolicy::fixture()),
            attack_init_scan: Arc::new(AttackInitScanPolicy::fixture()),
            choose_random_item: Arc::new(ChooseRandomItemPolicy::fixture()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_pe(code: &[u8], data: &[u8]) -> Vec<u8> {
        // Two-section PE32: .text at RVA 0x1000 (file 0x200), .rdata at RVA 0x2000 (file 0x400).
        let mut image = vec![0u8; 0x600];
        image[..2].copy_from_slice(b"MZ");
        image[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        image[0x80..0x84].copy_from_slice(b"PE\0\0");
        image[0x84..0x86].copy_from_slice(&0x14cu16.to_le_bytes());
        image[0x86..0x88].copy_from_slice(&2u16.to_le_bytes());
        image[0x94..0x96].copy_from_slice(&0x60u16.to_le_bytes());
        image[0x98..0x9a].copy_from_slice(&0x10bu16.to_le_bytes());
        // ImageBase = 0x400000, SizeOfImage = 0x3000.
        image[0xb4..0xb8].copy_from_slice(&0x40_0000u32.to_le_bytes());
        image[0xd0..0xd4].copy_from_slice(&0x3000u32.to_le_bytes());
        // Section 0 (.text): VirtualSize=0x200, VirtualAddress=0x1000, RawSize=0x200, RawPtr=0x200, Char=RX
        for (at, val) in [
            (0x100, 0x200u32),
            (0x104, 0x1000),
            (0x108, 0x200),
            (0x10c, 0x200),
            (0x11c, 0x6000_0020),
            // Section 1 (.rdata): VirtualSize=0x200, VirtualAddress=0x2000, RawSize=0x200, RawPtr=0x400, Char=R
            (0x128, 0x200),
            (0x12c, 0x2000),
            (0x130, 0x200),
            (0x134, 0x400),
            (0x144, 0x4000_0040),
        ] {
            image[at..at + 4].copy_from_slice(&val.to_le_bytes());
        }
        image[0x200..0x200 + code.len()].copy_from_slice(code);
        image[0x400..0x400 + data.len()].copy_from_slice(data);
        image
    }

    fn origin() -> AssetIdentity {
        AssetIdentity {
            edition: "synthetic".into(),
            version: "test".into(),
            source: "synthetic:engine-rng".into(),
        }
    }

    fn rel32(from_va: u32, target_va: u32) -> [u8; 4] {
        target_va
            .wrapping_sub(from_va.wrapping_add(4))
            .to_le_bytes()
    }

    #[test]
    fn engine_seed_policy_reads_windows_and_accumulates_or_selects_fixed_seed() {
        let base = 0x40_1000u32;
        let acc_slot = -0x40a4_i32;
        let word_slot = -0x40c4_i32;
        let primary_va = 0x40_2080u32;
        let seed_va = 0x40_1180u32;
        let sec_init_va = 0x40_11c0u32;
        let wrap_off = 0x80usize;
        let wrap_va = base + wrap_off as u32;

        let mut code = vec![0x90u8; 0x100];
        // acc_mix at offset 0x00 (21 bytes)
        let mut acc = Vec::new();
        acc.extend([0x8b, 0x85]);
        acc.extend(word_slot.to_le_bytes());
        acc.extend([0x33, 0x85]);
        acc.extend(acc_slot.to_le_bytes());
        acc.extend([0xc1, 0xc0, 5]); // synthetic rotate = 5
        acc.extend([0x89, 0x85]);
        acc.extend(acc_slot.to_le_bytes());
        code[0x00..acc.len()].copy_from_slice(&acc);

        // seed_branch at offset 0x20 (53 bytes)
        let branch_va = base + 0x20;
        let mut branch = Vec::new();
        branch.extend([0x8b, 0x41, 0x30, 0x8b, 0x0d]);
        branch.extend(primary_va.to_le_bytes());
        branch.extend([0xf7, 0x40, 0x38]);
        branch.extend(0x4000u32.to_le_bytes()); // synthetic flag mask
        branch.extend([0x76, 0x11, 0x68]);
        branch.extend(0xabcd_ef01u32.to_le_bytes()); // synthetic fixed seed
        branch.push(0xe8);
        branch.extend(rel32(branch_va + branch.len() as u32, seed_va));
        branch.push(0x68);
        branch.extend(0xabcd_ef01u32.to_le_bytes());
        branch.extend([0xeb, 0x0d, 0x8b, 0xb5]);
        branch.extend(acc_slot.to_le_bytes());
        branch.push(0x56);
        branch.push(0xe8);
        branch.extend(rel32(branch_va + branch.len() as u32, seed_va));
        branch.push(0x56);
        branch.push(0xe8);
        branch.extend(rel32(branch_va + branch.len() as u32, wrap_va));
        assert_eq!(branch.len(), 53);
        code[0x20..0x20 + branch.len()].copy_from_slice(&branch);

        // secondary_wrapper at offset 0x80 (20 bytes)
        let mut wrap = Vec::new();
        wrap.extend([0x55, 0x8b, 0xec, 0xff, 0x75, 0x08, 0xe8]);
        wrap.extend(rel32(wrap_va + wrap.len() as u32, sec_init_va));
        wrap.extend([0x83, 0xc4, 0x04, 0x5d, 0xe9]);
        wrap.extend(rel32(wrap_va + wrap.len() as u32, 0x40_11f0));
        assert_eq!(wrap.len(), 20);
        code[wrap_off..wrap_off + wrap.len()].copy_from_slice(&wrap);

        let image = synthetic_pe(&code, &[]);
        let binding = EngineSeedBinding {
            origin: origin(),
            image_sha256: sha256(&image),
            accumulator_mix: SourceWindow {
                va: base,
                len: acc.len() as u32,
                digest: sha256(&acc),
            },
            seed_branch: SourceWindow {
                va: branch_va,
                len: branch.len() as u32,
                digest: sha256(&branch),
            },
            secondary_wrapper: SourceWindow {
                va: wrap_va,
                len: wrap.len() as u32,
                digest: sha256(&wrap),
            },
        };
        let budget = RuleInputBudget {
            image_bytes: 4096,
            profile_bytes: 256,
            sections: 4,
        };
        let policy = EngineSeedPolicy::read(&image, binding.clone(), budget).unwrap();
        assert_eq!(policy.rotate_bits(), 5);
        assert_eq!(policy.fixed_seed_flag(), 0x4000);
        assert_eq!(policy.fixed_seed(), 0xabcd_ef01);
        assert_eq!(policy.primary_state_va(), primary_va);
        assert_eq!(policy.seed_helper_va(), seed_va);
        assert_eq!(policy.secondary_init_va(), sec_init_va);

        let expected_acc = (0x1111_2222u32.rotate_left(5) ^ 0x3333_4444).rotate_left(5);
        assert_eq!(
            policy.accumulate_slots(&[0x1111_2222, 0x3333_4444]),
            expected_acc
        );
        assert_eq!(
            policy.select_seed(0x0000, &[0x1111_2222, 0x3333_4444]),
            expected_acc
        );
        assert_eq!(
            policy.select_seed(0x4000, &[0x1111_2222, 0x3333_4444]),
            0xabcd_ef01
        );

        // Mutating the fixed seed push to disagree between primary/secondary must refuse.
        let mut bad_code = code;
        bad_code[0x20 + 19] ^= 1;
        let bad_image = synthetic_pe(&bad_code, &[]);
        let mut bad_binding = binding;
        bad_binding.image_sha256 = sha256(&bad_image);
        bad_binding.seed_branch.digest = sha256(&bad_code[0x20..0x20 + 53]);
        assert!(matches!(
            EngineSeedPolicy::read(&bad_image, bad_binding, budget)
                .unwrap_err()
                .problem,
            Problem::SeedBranch
        ));
    }

    #[test]
    fn race_resolution_policy_decodes_table_and_evaluates_random_vs_fixed_slots() {
        let base = 0x40_1000u32;
        let table_va = 0x40_2010u32;
        let primary_va = 0x40_2080u32;
        let draw_va = 0x40_1190u32;
        let mut data = vec![0u8; 0x40];
        let pairs = [(1u32, 1u32), (2, 2), (4, 4), (8, 3), (16, 5)];
        for (i, &(pref, race)) in pairs.iter().enumerate() {
            data[0x10 + i * 8..0x14 + i * 8].copy_from_slice(&pref.to_le_bytes());
            data[0x14 + i * 8..0x18 + i * 8].copy_from_slice(&race.to_le_bytes());
        }

        let mut code = Vec::new();
        code.extend([0x8b, 0x86]);
        code.extend(0x2bcu32.to_le_bytes());
        code.extend([0x83, 0xe0, 0x40, 0x83, 0xc8, 0x01, 0x89, 0x86]);
        code.extend(0x2bcu32.to_le_bytes());
        code.extend([0x8b, 0x8e]);
        code.extend(0x2bcu32.to_le_bytes());
        code.extend([0x83, 0xe1, 0xbf, 0xf6, 0xc1, 0x20, 0x74, 0x1e, 0xff, 0x35]);
        code.extend(primary_va.to_le_bytes());
        code.push(0xe8);
        code.extend(rel32(base + code.len() as u32, draw_va));
        code.push(0xb9);
        code.extend(4u32.to_le_bytes());
        code.extend([0x83, 0xc4, 0x04, 0xf7, 0xe1, 0x42, 0x89, 0x96]);
        code.extend(0x2c0u32.to_le_bytes());
        code.extend([0xeb, 0x22, 0x33, 0xc0, 0x66, 0x90, 0x39, 0x0c, 0xc5]);
        code.extend(table_va.to_le_bytes());
        code.extend([
            0x74, 0x08, 0x40, 0x83, 0xf8, 0x05, 0x72, 0xf1, 0xeb, 0x0d, 0x8b, 0x04, 0xc5,
        ]);
        code.extend((table_va + 4).to_le_bytes());
        code.extend([0x89, 0x86]);
        code.extend(0x2c0u32.to_le_bytes());
        code.extend([0x8b, 0x86]);
        code.extend(0x2c0u32.to_le_bytes());
        code.extend([
            0x83, 0xf8, 0x01, 0x72, 0x20, 0x83, 0xf8, 0x06, 0x73, 0x1b, 0x47, 0x83, 0xc3, 0x04,
            0x83, 0xff, 0x18,
        ]);
        assert_eq!(code.len(), 119);
        let reset_off = 0x90usize;
        let reset_va = base + reset_off as u32;
        let mut text = vec![0x90u8; 0x100];
        text[..code.len()].copy_from_slice(&code);
        let mut reset = vec![0xc7, 0x86];
        reset.extend(0x2bcu32.to_le_bytes());
        reset.extend(0x60u32.to_le_bytes());
        assert_eq!(reset.len(), 10);
        text[reset_off..reset_off + reset.len()].copy_from_slice(&reset);

        let image = synthetic_pe(&text, &data);
        let policy = RaceResolutionPolicy::read(
            &image,
            RaceResolutionBinding {
                origin: origin(),
                image_sha256: sha256(&image),
                race_resolution: SourceWindow {
                    va: base,
                    len: code.len() as u32,
                    digest: sha256(&code),
                },
                player_reset: SourceWindow {
                    va: reset_va,
                    len: reset.len() as u32,
                    digest: sha256(&reset),
                },
            },
            RuleInputBudget {
                image_bytes: 4096,
                profile_bytes: 256,
                sections: 4,
            },
        )
        .unwrap();

        assert_eq!(policy.slot_count(), 24);
        assert_eq!(policy.default_race_pref(), 0x60);
        assert_eq!(policy.random_race_count(), 4);
        assert_eq!(policy.fixed_table(), &pairs);
        assert_eq!(policy.draw_helper_va(), draw_va);

        // Fixed preferences never invoke the draw closure.
        assert_eq!(
            policy
                .resolve_slot(0x48, false, |_| Err("must not draw"))
                .unwrap(),
            Some(3)
        );
        // Forced default overrides random flag to forced_race_pref without drawing.
        assert_eq!(
            policy
                .resolve_slot(0x60, true, |_| Err("must not draw"))
                .unwrap(),
            Some(1)
        );
        // Random preference draws once with count=4 and maps 0..4 to 1..=4.
        let mut drawn_with = None;
        let race = policy
            .resolve_slot::<&str>(0x60, false, |count| {
                drawn_with = Some(count);
                Ok(2)
            })
            .unwrap();
        assert_eq!(drawn_with, Some(4));
        assert_eq!(race, Some(3));
        // Unknown fixed bit returns None without drawing.
        assert_eq!(
            policy
                .resolve_slot(0x00, false, |_| Err("must not draw"))
                .unwrap(),
            None
        );
    }

    #[test]
    fn wander_delay_policy_reads_bounds_and_clamps_minimum() {
        let base = 0x40_1000u32;
        let hi_slot = 0x40_2040u32;
        let lo_slot = 0x40_2044u32;
        let min_delay_va = 0x40_2048u32;
        let primary_va = 0x40_2080u32;
        let conv_va = 0x40_11a0u32;
        let sub_va = 0x40_11b0u32;
        let range_va = 0x40_11c0u32;
        let add_va = 0x40_11d0u32;

        let mut data = vec![0u8; 0x60];
        data[0x48..0x4c].copy_from_slice(&0.02_f32.to_le_bytes());

        let mut code = vec![0x90u8; 0x100];
        let build_init = |at_va: u32, imm: i8, slot: u32| {
            let mut b = vec![0x6a, imm as u8, 0x68];
            b.extend(slot.to_le_bytes());
            b.push(0xe8);
            b.extend(rel32(at_va + b.len() as u32, conv_va));
            b.extend([0x83, 0xc4, 0x08, 0xc3]);
            b
        };
        let hi = build_init(base, 12, hi_slot);
        let lo = build_init(base + 0x10, 4, lo_slot);
        code[0x00..0x10].copy_from_slice(&hi);
        code[0x10..0x20].copy_from_slice(&lo);

        let dur_va = base + 0x20;
        let mut dur = Vec::new();
        dur.extend([
            0x55, 0x8b, 0xec, 0x8b, 0x41, 0x30, 0x83, 0xec, 0x10, 0x85, 0xc0, 0x75, 0x05, 0xe8,
        ]);
        dur.extend(rel32(dur_va + dur.len() as u32, 0x40_11e0));
        dur.extend([0xf7, 0x80, 0x64, 0x01, 0x00, 0x00]);
        dur.extend(0x2000_0000u32.to_le_bytes());
        dur.extend([
            0x74, 0x1a, 0x83, 0xb8, 0x0c, 0x04, 0x00, 0x00, 0x00, 0x7f, 0x11, 0x8b, 0x45, 0x08,
            0x8b, 0x0d,
        ]);
        dur.extend(min_delay_va.to_le_bytes());
        dur.extend([0x89, 0x08, 0x8b, 0xe5, 0x5d, 0xc2, 0x04, 0x00, 0xa1]);
        dur.extend(lo_slot.to_le_bytes());
        dur.extend([0xff, 0x35]);
        dur.extend(primary_va.to_le_bytes());
        dur.extend([0x89, 0x45, 0xf0, 0xa1]);
        dur.extend(hi_slot.to_le_bytes());
        dur.extend([
            0x89, 0x45, 0xf4, 0x8d, 0x45, 0xf0, 0x50, 0x8d, 0x45, 0xf4, 0x50, 0x8d, 0x45, 0xfc,
            0x50, 0xe8,
        ]);
        dur.extend(rel32(dur_va + dur.len() as u32, sub_va));
        dur.extend([
            0x83, 0xc4, 0x0c, 0x8d, 0x4d, 0xf0, 0x50, 0x8d, 0x45, 0xf8, 0x50, 0xe8,
        ]);
        dur.extend(rel32(dur_va + dur.len() as u32, range_va));
        dur.extend([0x50, 0x8d, 0x45, 0xf0, 0x50, 0xff, 0x75, 0x08, 0xe8]);
        dur.extend(rel32(dur_va + dur.len() as u32, add_va));
        dur.extend([
            0x8b, 0x45, 0x08, 0x83, 0xc4, 0x0c, 0x8b, 0xe5, 0x5d, 0xc2, 0x04, 0x00,
        ]);
        assert_eq!(dur.len(), 136);
        code[0x20..0x20 + dur.len()].copy_from_slice(&dur);

        let getter_va = base + 0xc0;
        let mut getter = vec![0xb8];
        getter.extend(u32::from_be_bytes(*b"Awan").to_le_bytes());
        getter.push(0xc3);
        code[0xc0..0xc6].copy_from_slice(&getter);

        let image = synthetic_pe(&code, &data);
        let policy = WanderDelayPolicy::read(
            &image,
            WanderDelayBinding {
                origin: origin(),
                image_sha256: sha256(&image),
                wander_duration: SourceWindow {
                    va: dur_va,
                    len: dur.len() as u32,
                    digest: sha256(&dur),
                },
                high_init: SourceWindow {
                    va: base,
                    len: 16,
                    digest: sha256(&hi),
                },
                low_init: SourceWindow {
                    va: base + 0x10,
                    len: 16,
                    digest: sha256(&lo),
                },
                code_getter: SourceWindow {
                    va: getter_va,
                    len: 6,
                    digest: sha256(&getter),
                },
            },
            RuleInputBudget {
                image_bytes: 4096,
                profile_bytes: 256,
                sections: 4,
            },
        )
        .unwrap();

        assert_eq!(policy.ability_alias_str(), "Awan");
        assert_eq!(policy.low(), 4.0);
        assert_eq!(policy.high(), 12.0);
        assert_eq!(policy.min_delay(), 0.02);
        assert_eq!(policy.skip_unit_flag(), 0x2000_0000);
        assert_eq!(policy.clamp_delay(0.005), 0.02);
        assert_eq!(policy.clamp_delay(6.5), 6.5);
    }

    #[test]
    fn attack_init_scan_policy_reads_channel_and_cadence_windows() {
        let base = 0x40_1000u32;
        let idle_slot = 0x40_2050u32;
        let tgt_slot = 0x40_2054u32;
        let sec_real_va = 0x40_1190u32;
        let mul_va = 0x40_11a0u32;
        let conv_va = 0x40_11b0u32;
        let div_va = 0x40_11c0u32;

        let mut code = vec![0x90u8; 0x100];
        let mut scan = vec![0x8b, 0x47, 0x74, 0x23, 0x47, 0x70, 0x8b, 0x0d];
        scan.extend(idle_slot.to_le_bytes());
        scan.extend([0x83, 0xf8, 0xff, 0x8d, 0x45, 0x08, 0x0f, 0x45, 0x0d]);
        scan.extend(tgt_slot.to_le_bytes());
        scan.extend([0x6a, 2, 0x50, 0x89, 0x4d, 0x0c, 0xe8]);
        scan.extend(rel32(base + scan.len() as u32, sec_real_va));
        scan.extend([0x50, 0x8d, 0x45, 0x0c, 0x50, 0x8d, 0x45, 0xfc, 0x50, 0xe8]);
        scan.extend(rel32(base + scan.len() as u32, mul_va));
        scan.extend([0x83, 0xc4, 0x20]);
        assert_eq!(scan.len(), 53);
        code[0x00..53].copy_from_slice(&scan);

        let idle_va = base + 0x40;
        let mut idle = vec![
            0x55, 0x8b, 0xec, 0x83, 0xec, 0x08, 0x8d, 0x45, 0xfc, 0x6a, 2, 0x50, 0xe8,
        ];
        idle.extend(rel32(idle_va + idle.len() as u32, conv_va));
        idle.extend([
            0x83, 0xc4, 0x08, 0x50, 0x8d, 0x45, 0xf8, 0x6a, 1, 0x50, 0xe8,
        ]);
        idle.extend(rel32(idle_va + idle.len() as u32, conv_va));
        idle.extend([0x83, 0xc4, 0x08, 0x50, 0x68]);
        idle.extend(idle_slot.to_le_bytes());
        idle.push(0xe8);
        idle.extend(rel32(idle_va + idle.len() as u32, div_va));
        idle.extend([0x83, 0xc4, 0x0c, 0x8b, 0xe5, 0x5d, 0xc3]);
        assert_eq!(idle.len(), 53);
        code[0x40..0x40 + 53].copy_from_slice(&idle);

        let tgt_va = base + 0x80;
        let mut tgt = vec![0x6a, 1, 0x68];
        tgt.extend(tgt_slot.to_le_bytes());
        tgt.push(0xe8);
        tgt.extend(rel32(tgt_va + tgt.len() as u32, conv_va));
        tgt.extend([0x83, 0xc4, 0x08, 0xc3]);
        assert_eq!(tgt.len(), 16);
        code[0x80..0x90].copy_from_slice(&tgt);

        let image = synthetic_pe(&code, &[]);
        let policy = AttackInitScanPolicy::read(
            &image,
            AttackInitScanBinding {
                origin: origin(),
                image_sha256: sha256(&image),
                init_scan: SourceWindow {
                    va: base,
                    len: 53,
                    digest: sha256(&scan),
                },
                idle_cadence_init: SourceWindow {
                    va: idle_va,
                    len: 53,
                    digest: sha256(&idle),
                },
                target_cadence_init: SourceWindow {
                    va: tgt_va,
                    len: 16,
                    digest: sha256(&tgt),
                },
            },
            RuleInputBudget {
                image_bytes: 4096,
                profile_bytes: 256,
                sections: 4,
            },
        )
        .unwrap();

        assert_eq!(policy.channel(), 2);
        assert_eq!(policy.idle_cadence_ratio(), (1, 2));
        assert_eq!(policy.target_cadence(), 1.0);
        assert_eq!(policy.secondary_real_va(), sec_real_va);
        assert_eq!(policy.mul_va(), mul_va);
    }

    #[test]
    fn choose_random_item_policy_reads_wrapper_and_secondary_die_channel() {
        let base = 0x40_1000u32;
        let helper_va = base + 0x40;
        let draw_va = helper_va + 0x20;
        let sec_die_va = 0x40_11c0u32;

        let mut code = vec![0x90u8; 0x100];
        let mut wrapper = vec![
            0x55, 0x8b, 0xec, 0x6a, 0x00, 0x6a, 0x01, 0x6a, 0x00, 0xff, 0x75, 0x0c, 0xff, 0x75,
            0x08, 0xe8,
        ];
        wrapper.extend(rel32(base + wrapper.len() as u32, helper_va));
        wrapper.extend([0x83, 0xc4, 0x14, 0x5d, 0xc3]);
        assert_eq!(wrapper.len(), 25);
        code[0x00..25].copy_from_slice(&wrapper);

        let mut draw = vec![0x52, 0x6a, 35, 0xe8];
        draw.extend(rel32(draw_va + draw.len() as u32, sec_die_va));
        assert_eq!(draw.len(), 8);
        code[0x60..0x68].copy_from_slice(&draw);

        let image = synthetic_pe(&code, &[]);
        let policy = ChooseRandomItemPolicy::read(
            &image,
            ChooseRandomItemBinding {
                origin: origin(),
                image_sha256: sha256(&image),
                choose_ex_wrapper: SourceWindow {
                    va: base,
                    len: 25,
                    digest: sha256(&wrapper),
                },
                secondary_die_draw: SourceWindow {
                    va: draw_va,
                    len: 8,
                    digest: sha256(&draw),
                },
            },
            RuleInputBudget {
                image_bytes: 4096,
                profile_bytes: 256,
                sections: 4,
            },
        )
        .unwrap();

        assert_eq!(policy.channel(), 35);
        assert_eq!(policy.helper_va(), helper_va);
        assert_eq!(policy.secondary_die_va(), sec_die_va);
    }
}

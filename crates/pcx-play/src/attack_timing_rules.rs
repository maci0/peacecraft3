//! Source-bound `CAbilityAttack` acquisition cadence, reaction delay, range buffer,
//! and acquire-range floor decoded from the reviewed Legacy 1.29.2.9231 executable
//! (`Warcraft III.exe`, SHA-256 `3f2ed0120d80578bf07e4423296dade1adfb959d59a2d20a7584224559570eed`)
//! together with `[Misc]` profile scalars (`AttackHalfAngle`, `ReactionDelay`).
use crate::{neutral_rule_input::Pe, script_numeric::NumericPolicy, script_random::real};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rules {
    /// Idle `0xd01c1` scan period (`0x11b4c70`, `1.0 / 2.0 = 0.5s` in 1.29.2.9231).
    pub idle_scan_period: f32,
    /// Engaged `0xd01c1` scan period (`0x11b4c80`, `1.0s` in 1.29.2.9231).
    pub engaged_scan_period: f32,
    /// Idle re-enter `0xd01c1` delay (`0x10db058`, `0.01s` in 1.29.2.9231).
    pub idle_rearm_delay: f32,
    /// Mid-swing weapon range motion buffer (`0x11b4c68`, `100.0` in 1.29.2.9231).
    pub range_motion_buffer: f32,
    /// `SetUnitAcquireRange` lower bound (`0x112d80c`, `50.0` in 1.29.2.9231); requests
    /// at or below this bound leave the unit's current acquire range unchanged (`0x69c950`).
    pub acquire_range_min: f32,
    /// Default missile speed when `UnitProfile` omits `Missilespeed`
    /// (`0x406ad0` -> `0x113d530`, read on absent count at `0x5c3f7a..0x5c3f89`;
    /// `1500.0` in 1.29.2.9231).
    pub default_missile_speed: f32,
    /// Secondary RNG channel for initial `0xd01c1` jitter (`0xb192a7`, channel `2`).
    pub initial_scan_channel: usize,
    /// Secondary RNG channel for `0xd01af` reaction delay (`0xb2524f`, channel `9`).
    pub reaction_delay_channel: usize,
    /// `[Misc]/AttackHalfAngle` (radians, `0xb1d929` -> `0x7ff310` -> `0x8bbaa0`).
    pub attack_half_angle: f32,
    /// `[Misc]/ReactionDelay` (seconds, `0xb25220` -> `0xd01af`).
    pub reaction_delay: f32,
}

/// Exact sum of instruction and data windows read by [`Rules::read`].
pub const INPUT_BYTES: usize = 40 + 12 + 12 + 12 + 13 + 30 + 18 + 10 + 10 + 4 + 5 + 8 + 18 + 13;

fn word(bytes: &[u8], at: usize) -> Result<u32, String> {
    bytes
        .get(at..at.saturating_add(4))
        .and_then(|b| b.try_into().ok())
        .map(u32::from_le_bytes)
        .ok_or_else(|| "attack timing truncated operand".into())
}

fn shape(bytes: &[u8], at: usize, expected: &[u8]) -> Result<(), String> {
    if bytes.get(at..at.saturating_add(expected.len())) == Some(expected) {
        Ok(())
    } else {
        Err("attack timing instruction changed".into())
    }
}

fn call(bytes: &[u8], base: u32, at: usize, target: u32) -> Result<(), String> {
    shape(bytes, at, &[0xe8])?;
    if base
        .wrapping_add(at as u32 + 5)
        .wrapping_add(word(bytes, at + 1)?)
        != target
    {
        return Err("attack timing call target changed".into());
    }
    Ok(())
}

fn read_i32_init(
    read: &mut impl FnMut(u32, usize, bool) -> Result<Vec<u8>, String>,
    site: u32,
) -> Result<(u32, f32), String> {
    let code = read(site, 12, true)?;
    shape(&code, 0, &[0x6a])?;
    shape(&code, 2, &[0x68])?;
    call(&code, site, 7, 0x9a1620)?;
    let imm = i32::from(code[1] as i8);
    let va = word(&code, 3)?;
    let value = f32::from_bits(
        real::from_i32(imm).map_err(|e| format!("attack timing init {site:#x}: {e}"))?,
    );
    Ok((va, value))
}

impl Rules {
    /// Decodes all native `CAbilityAttack` timing scalars from a raw PE `image`
    /// and reads `[Misc]/AttackHalfAngle` and `[Misc]/ReactionDelay` from `profiles`.
    pub fn read_image(
        image: &[u8],
        budget: crate::unit_activity::RuleInputBudget,
        numeric: &NumericPolicy,
        profiles: &[(&str, &[u8])],
    ) -> Result<Self, String> {
        if image.len() > budget.image_bytes {
            return Err("attack timing image budget exceeded".into());
        }
        let pe = Pe::parse(image, budget).map_err(|e| e.to_string())?;
        Self::read(
            &pe,
            numeric,
            profiles,
            budget.image_bytes,
            budget.profile_bytes,
        )
    }

    /// Decodes all native `CAbilityAttack` timing scalars from `pe` and reads
    /// `[Misc]/AttackHalfAngle` and `[Misc]/ReactionDelay` from `profiles`.
    pub(crate) fn read(
        pe: &Pe<'_>,
        numeric: &NumericPolicy,
        profiles: &[(&str, &[u8])],
        code_budget: usize,
        profile_bytes: usize,
    ) -> Result<Self, String> {
        if code_budget < INPUT_BYTES {
            return Err("attack timing source budget exceeded".into());
        }
        let misc = pcx_objects::editor::misc::AttackTimingRules::read(profiles, profile_bytes)?;
        Self::decode(
            &mut |va, len, code| {
                pe.read_from(va, code)
                    .map_err(|e| e.to_string())?
                    .get(..len)
                    .map(<[u8]>::to_vec)
                    .ok_or_else(|| format!("attack timing truncated at {va:#x}"))
            },
            numeric,
            misc.attack_half_angle,
            misc.reaction_delay,
        )
    }

    fn decode(
        read: &mut impl FnMut(u32, usize, bool) -> Result<Vec<u8>, String>,
        numeric: &NumericPolicy,
        attack_half_angle: f32,
        reaction_delay: f32,
    ) -> Result<Self, String> {
        if !attack_half_angle.is_finite()
            || attack_half_angle < 0.0
            || !reaction_delay.is_finite()
            || reaction_delay < 0.0
        {
            return Err("attack timing misc scalar invalid".into());
        }
        // 0x4166c6: idle_scan_period = div(from_i32(num), from_i32(denom)) -> [idle_va]
        let idle_init = read(0x4166c6, 40, true)?;
        shape(&idle_init, 0, &[0x8d, 0x45, 0xfc, 0x6a])?;
        let denom = i32::from(idle_init[4] as i8);
        shape(&idle_init, 5, &[0x50])?;
        call(&idle_init, 0x4166c6, 6, 0x9a1620)?;
        shape(
            &idle_init,
            11,
            &[0x83, 0xc4, 0x08, 0x50, 0x8d, 0x45, 0xf8, 0x6a],
        )?;
        let num = i32::from(idle_init[19] as i8);
        shape(&idle_init, 20, &[0x50])?;
        call(&idle_init, 0x4166c6, 21, 0x9a1620)?;
        shape(&idle_init, 26, &[0x83, 0xc4, 0x08, 0x50, 0x68])?;
        let idle_va = word(&idle_init, 31)?;
        call(&idle_init, 0x4166c6, 35, numeric.division_va())?;
        let idle_scan_period = f32::from_bits(
            numeric
                .division(
                    real::from_i32(num).map_err(|e| format!("attack timing idle num: {e}"))?,
                    real::from_i32(denom).map_err(|e| format!("attack timing idle denom: {e}"))?,
                )
                .map_err(|e| format!("attack timing idle div: {e}"))?,
        );

        let (engaged_va, engaged_scan_period) = read_i32_init(read, 0x416700)?;
        let (range_buf_va, range_motion_buffer) = read_i32_init(read, 0x416710)?;
        let (acquire_min_va, acquire_range_min) = read_i32_init(read, 0x401640)?;

        // 0x69c950: SetUnitAcquireRange threshold comparison (comiss xmm0, [acquire_min_va]; jae)
        let acq_cmp = read(0x69c950, 13, true)?;
        shape(&acq_cmp, 0, &[0xf3, 0x0f, 0x10, 0x05])?;
        if word(&acq_cmp, 4)? != acquire_min_va {
            return Err("attack timing acquire-range minimum operand differs".into());
        }
        shape(&acq_cmp, 8, &[0x0f, 0x2f, 0x00, 0x73, 0x09])?;

        // 0xb19294: initial 0xd01c1 scan uses idle_va/engaged_va and SecondaryReal(channel)
        let init_scan = read(0xb19294, 30, true)?;
        shape(&init_scan, 0, &[0x8b, 0x0d])?;
        if word(&init_scan, 2)? != idle_va {
            return Err("attack timing initial idle scan operand differs".into());
        }
        shape(
            &init_scan,
            6,
            &[0x83, 0xf8, 0xff, 0x8d, 0x45, 0x08, 0x0f, 0x45, 0x0d],
        )?;
        if word(&init_scan, 15)? != engaged_va {
            return Err("attack timing initial engaged scan operand differs".into());
        }
        shape(&init_scan, 19, &[0x6a])?;
        let initial_scan_channel = usize::from(init_scan[20]);
        shape(&init_scan, 21, &[0x50, 0x89, 0x4d, 0x0c])?;
        call(&init_scan, 0xb19294, 25, 0x69a030)?;

        // 0xb1c53d: periodic 0xd01c1 reschedule uses the same idle_va/engaged_va
        let periodic = read(0xb1c53d, 18, true)?;
        shape(&periodic, 0, &[0x8b, 0x0d])?;
        if word(&periodic, 2)? != idle_va {
            return Err("attack timing periodic idle scan operand differs".into());
        }
        shape(
            &periodic,
            6,
            &[0x83, 0xf8, 0xff, 0x6a, 0x00, 0x0f, 0x45, 0x0d],
        )?;
        if word(&periodic, 14)? != engaged_va {
            return Err("attack timing periodic engaged scan operand differs".into());
        }

        // 0xb235d6 / 0xb22c54: idle re-enter 0xd01c1 delay
        let rearm1 = read(0xb235d6, 10, true)?;
        let rearm2 = read(0xb22c54, 10, true)?;
        shape(&rearm1, 0, &[0x68, 0xc1, 0x01, 0x0d, 0x00, 0x68])?;
        shape(&rearm2, 0, &[0x68, 0xc1, 0x01, 0x0d, 0x00, 0x68])?;
        let rearm_va = word(&rearm1, 6)?;
        if word(&rearm2, 6)? != rearm_va {
            return Err("attack timing idle rearm delay operands differ".into());
        }
        let idle_rearm_delay = f32::from_bits(word(&read(rearm_va, 4, false)?, 0)?);

        // 0xb1d8e7: weapon range motion buffer operand
        let buf_ref = read(0xb1d8e7, 5, true)?;
        shape(&buf_ref, 0, &[0x68])?;
        if word(&buf_ref, 1)? != range_buf_va {
            return Err("attack timing range motion buffer operand differs".into());
        }

        // 0xb2524f: ReactionDelay SecondaryReal(channel)
        let react = read(0xb2524f, 8, true)?;
        shape(&react, 0, &[0x6a])?;
        let reaction_delay_channel = usize::from(react[1]);
        shape(&react, 2, &[0x50])?;
        call(&react, 0xb2524f, 3, 0x69a030)?;

        // 0x406ad0: default missile speed = from_i32(imm32) -> [default_speed_va]
        let default_speed_init = read(0x406ad0, 18, true)?;
        shape(&default_speed_init, 0, &[0x68])?;
        let default_speed_imm = word(&default_speed_init, 1)? as i32;
        shape(&default_speed_init, 5, &[0x68])?;
        let default_speed_va = word(&default_speed_init, 6)?;
        call(&default_speed_init, 0x406ad0, 10, 0x9a1620)?;
        shape(&default_speed_init, 15, &[0x83, 0xc4, 0x08])?;
        let default_missile_speed = f32::from_bits(
            real::from_i32(default_speed_imm)
                .map_err(|e| format!("attack timing default missile speed: {e}"))?,
        );

        // 0x5c3f7a: absent Missilespeed fallback reads [default_speed_va]
        let default_speed_ref = read(0x5c3f7a, 13, true)?;
        shape(&default_speed_ref, 0, &[0x8b, 0x45, 0x08, 0x8b, 0x0d])?;
        if word(&default_speed_ref, 5)? != default_speed_va {
            return Err("attack timing default missile speed operand differs".into());
        }
        shape(&default_speed_ref, 9, &[0x5f, 0x5e, 0x89, 0x08])?;

        for scalar in [
            idle_scan_period,
            engaged_scan_period,
            idle_rearm_delay,
            range_motion_buffer,
            acquire_range_min,
            default_missile_speed,
        ] {
            if !scalar.is_finite() || scalar <= 0.0 {
                return Err("attack timing decoded scalar must be finite and positive".into());
            }
        }
        Ok(Self {
            idle_scan_period,
            engaged_scan_period,
            idle_rearm_delay,
            range_motion_buffer,
            acquire_range_min,
            default_missile_speed,
            initial_scan_channel,
            reaction_delay_channel,
            attack_half_angle,
            reaction_delay,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    type Memory = Vec<(u32, Vec<u8>)>;

    fn rel(base: u32, at: u32, target: u32) -> [u8; 4] {
        target.wrapping_sub(base + at + 5).to_le_bytes()
    }

    fn fixture() -> (Memory, NumericPolicy) {
        let (image, binding, budget) = crate::script_numeric::tests::fixture();
        let numeric = NumericPolicy::read(&image, binding, budget, 64).unwrap();
        let idle_va = 0x71000_u32;
        let engaged_va = 0x71004_u32;
        let buf_va = 0x71008_u32;
        let acq_va = 0x7100c_u32;
        let rearm_va = 0x71010_u32;
        let default_speed_va = 0x71014_u32;

        let mut idle_init = Vec::new();
        idle_init.extend([0x8d, 0x45, 0xfc, 0x6a, 4, 0x50, 0xe8]);
        idle_init.extend(rel(0x4166c6, 6, 0x9a1620));
        idle_init.extend([
            0x83, 0xc4, 0x08, 0x50, 0x8d, 0x45, 0xf8, 0x6a, 3, 0x50, 0xe8,
        ]);
        idle_init.extend(rel(0x4166c6, 21, 0x9a1620));
        idle_init.extend([0x83, 0xc4, 0x08, 0x50, 0x68]);
        idle_init.extend(idle_va.to_le_bytes());
        idle_init.push(0xe8);
        idle_init.extend(rel(0x4166c6, 35, numeric.division_va()));
        assert_eq!(idle_init.len(), 40);

        let i32_init = |site: u32, imm: u8, va: u32| {
            let mut b = vec![0x6a, imm, 0x68];
            b.extend(va.to_le_bytes());
            b.push(0xe8);
            b.extend(rel(site, 7, 0x9a1620));
            b
        };

        let mut acq_cmp = vec![0xf3, 0x0f, 0x10, 0x05];
        acq_cmp.extend(acq_va.to_le_bytes());
        acq_cmp.extend([0x0f, 0x2f, 0x00, 0x73, 0x09]);

        let mut init_scan = vec![0x8b, 0x0d];
        init_scan.extend(idle_va.to_le_bytes());
        init_scan.extend([0x83, 0xf8, 0xff, 0x8d, 0x45, 0x08, 0x0f, 0x45, 0x0d]);
        init_scan.extend(engaged_va.to_le_bytes());
        init_scan.extend([0x6a, 5, 0x50, 0x89, 0x4d, 0x0c, 0xe8]);
        init_scan.extend(rel(0xb19294, 25, 0x69a030));

        let mut periodic = vec![0x8b, 0x0d];
        periodic.extend(idle_va.to_le_bytes());
        periodic.extend([0x83, 0xf8, 0xff, 0x6a, 0x00, 0x0f, 0x45, 0x0d]);
        periodic.extend(engaged_va.to_le_bytes());

        let mut rearm = vec![0x68, 0xc1, 0x01, 0x0d, 0x00, 0x68];
        rearm.extend(rearm_va.to_le_bytes());

        let mut buf_ref = vec![0x68];
        buf_ref.extend(buf_va.to_le_bytes());

        let mut react = vec![0x6a, 11, 0x50, 0xe8];
        react.extend(rel(0xb2524f, 3, 0x69a030));

        let mut default_speed_init = vec![0x68];
        default_speed_init.extend(1250_i32.to_le_bytes());
        default_speed_init.push(0x68);
        default_speed_init.extend(default_speed_va.to_le_bytes());
        default_speed_init.push(0xe8);
        default_speed_init.extend(rel(0x406ad0, 10, 0x9a1620));
        default_speed_init.extend([0x83, 0xc4, 0x08]);

        let mut default_speed_ref = vec![0x8b, 0x45, 0x08, 0x8b, 0x0d];
        default_speed_ref.extend(default_speed_va.to_le_bytes());
        default_speed_ref.extend([0x5f, 0x5e, 0x89, 0x08]);

        let memory = vec![
            (0x4166c6, idle_init),
            (0x416700, i32_init(0x416700, 2, engaged_va)),
            (0x416710, i32_init(0x416710, 75, buf_va)),
            (0x401640, i32_init(0x401640, 40, acq_va)),
            (0x69c950, acq_cmp),
            (0xb19294, init_scan),
            (0xb1c53d, periodic),
            (0xb235d6, rearm.clone()),
            (0xb22c54, rearm),
            (rearm_va, 0.0625_f32.to_bits().to_le_bytes().to_vec()),
            (0xb1d8e7, buf_ref),
            (0xb2524f, react),
            (0x406ad0, default_speed_init),
            (0x5c3f7a, default_speed_ref),
        ];
        (memory, numeric)
    }

    fn decode(memory: &Memory, numeric: &NumericPolicy) -> Result<Rules, String> {
        Rules::decode(
            &mut |va, n, _| {
                memory
                    .iter()
                    .find_map(|(base, b)| {
                        va.checked_sub(*base)
                            .and_then(|at| b.get(at as usize..at as usize + n))
                            .map(<[u8]>::to_vec)
                    })
                    .ok_or_else(|| format!("missing fixture {va:#x}"))
            },
            numeric,
            0.375,
            0.125,
        )
    }

    #[test]
    fn attack_timing_rules_follow_nonstock_operands_and_reject_drift() {
        let (memory, numeric) = fixture();
        let rules = decode(&memory, &numeric).unwrap();
        assert_eq!(rules.idle_scan_period, 0.75);
        assert_eq!(rules.engaged_scan_period, 2.0);
        assert_eq!(rules.idle_rearm_delay, 0.0625);
        assert_eq!(rules.range_motion_buffer, 75.0);
        assert_eq!(rules.acquire_range_min, 40.0);
        assert_eq!(rules.default_missile_speed, 1250.0);
        assert_eq!(rules.initial_scan_channel, 5);
        assert_eq!(rules.reaction_delay_channel, 11);
        assert_eq!(rules.attack_half_angle, 0.375);
        assert_eq!(rules.reaction_delay, 0.125);

        // Mutating any bound opcode, operand, or call target rejects decoding.
        for (va, at) in [
            (0x4166c6, 31),
            (0x4166c6, 36),
            (0x416700, 3),
            (0x416710, 3),
            (0x401640, 3),
            (0x69c950, 4),
            (0x69c950, 11),
            (0xb19294, 2),
            (0xb19294, 15),
            (0xb19294, 26),
            (0xb1c53d, 2),
            (0xb1c53d, 14),
            (0xb235d6, 6),
            (0xb22c54, 6),
            (0xb1d8e7, 1),
            (0xb2524f, 4),
            (0x406ad0, 6),
            (0x5c3f7a, 5),
        ] {
            let (mut mutated, numeric) = fixture();
            mutated.iter_mut().find(|(b, _)| *b == va).unwrap().1[at] ^= 1;
            assert!(decode(&mutated, &numeric).is_err(), "{va:#x}+{at}");
        }
    }

    #[test]
    #[ignore = "requires PCX_WAR3_EXE pointing to Legacy 1.29.2.9231"]
    fn selected_image_decodes_native_attack_timing_constants() {
        let (image, _, numeric, budget) =
            crate::unit_activity::heading::tests::selected_numeric_image();
        let pe = Pe::parse(&image, budget).unwrap();
        let misc = b"[Misc]\nAttackHalfAngle=0.5\nReactionDelay=0.25\n";
        let rules = Rules::read(&pe, &numeric, &[("synthetic", misc)], INPUT_BYTES, 4096).unwrap();
        assert_eq!(rules.idle_scan_period, 0.5);
        assert_eq!(rules.engaged_scan_period, 1.0);
        assert_eq!(rules.idle_rearm_delay, 0.01);
        assert_eq!(rules.range_motion_buffer, 100.0);
        assert_eq!(rules.acquire_range_min, 50.0);
        assert_eq!(rules.default_missile_speed, 1500.0);
        assert_eq!(rules.initial_scan_channel, 2);
        assert_eq!(rules.reaction_delay_channel, 9);
        assert_eq!(rules.attack_half_angle, 0.5);
        assert_eq!(rules.reaction_delay, 0.25);
        assert!(Rules::read(&pe, &numeric, &[("synthetic", misc)], INPUT_BYTES - 1, 4096).is_err());
    }
}

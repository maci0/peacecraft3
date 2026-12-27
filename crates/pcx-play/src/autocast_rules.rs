//! Ordinary autocast OFF capability bound to named selected-client ability classes.
use crate::{
    neutral_player::{RuleInputBudget, Sha256Digest, sha256},
    neutral_rule_input::Pe,
    pe_image::occurrences,
    scripts::AssetIdentity,
};

#[path = "autocast_clock.rs"]
pub mod clock;
#[path = "autocast_slow_rules.rs"]
pub mod slow;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Outcome {
    Retry,
    Accepted { rearm_after: f32 },
}

/// What the shared ON handler does beyond the state bit, decoded from the class.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Enable {
    /// Abilities of the same unit with an equal nonzero group are switched OFF by this ON.
    pub group: u32,
    /// Game seconds from the ON until the first automatic-cast evaluation.
    pub first_tick: f32,
}
/// Delays returned by the common tick's retry and minimum-after-cast virtuals.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TickTiming {
    pub retry: f32,
    pub minimum_after_cast: f32,
}

/// Decoded necessary candidate condition from a class's periodic autocast filter
/// (`+0x3f4` / `+0x3f8` / `+0x450` / `+0x454` / `+0x458`). When no unit satisfies
/// this condition, periodic `+0x450` is guaranteed to return null and `0xb9d120`
/// rearms `0xd01c2` with `TickTiming::retry`.
#[derive(Clone, Debug, PartialEq)]
pub enum NegativeFilter {
    /// `+0x458` unconditionally returns 0 (`xor eax, eax; ret 8` — arrow/orb classes).
    NeverSelects,
    /// `+0x458` rejects `arg2 == 0`, which periodic `+0x454` always passes (`AUfu`).
    ReactiveOnly,
    /// `+0x3f8` rejects units whose `max_life - life < threshold` (via `0x9a00b0` and
    /// `[0x112d810]`), optionally exempting `ABnP` (`CAbilityBuildInProgress`) and
    /// explicitly rejecting dead units (`[unit+0x164] & 0x100`).
    WoundedUnit {
        threshold: f32,
        skip_under_construction: bool,
        reject_dead: bool,
    },
    /// `+0x458` requires candidate `[unit+0x3f4]` (`CAbilityAttack`) with an active attack
    /// target (`+0x70`), optionally gated on a ranked data column equaling `empty_data` and
    /// optionally requiring `ALLIANCE_HELP_RESPONSE` between caster and victim.
    AttackingUnit {
        data_gate: Option<(String, f32)>,
        help_response_alliance: Option<i32>,
    },
    /// `+0x3f8` rejects live non-corpse units (`[unit+0x164] & 0x100` required unless
    /// carrying corpses via `0xb980e0`).
    CorpseTarget,
    /// `CAbilityWeb` (`Aweb`): `+0x3f8` requires `CAbilityMove` and `+0x458` runs
    /// `0xb9ca70` + `0x6d7e90` + `0x6d7e30`. Combined with air-only authored `targs`,
    /// no candidate qualifies when no live `movetp == "fly"` unit exists.
    AirUnit,
    /// `CAbilityAutoDispelMagic` (`Aadm`): `+0x458` runs `0xb9ca70` + `0x69df20` +
    /// `0x6d76a0` (dispellable buff check). When no unit carries any active buff,
    /// timed/summon expiration, or illusion state, no candidate qualifies.
    DispellableBuff,
    /// `CAbilityParasite` (`ANpa`): `+0x3f8` rejects `target+0x454 & 4` and
    /// `+0x458` runs `0xb9ca70` + `0x6d6570('BNpa')` + `0xbb8630`. Combined with
    /// scan range and `targs` alliance gating, no candidate qualifies when no
    /// eligible target is in range.
    ParasiteTarget,
}

#[derive(Clone, Debug)]
pub struct Class {
    pub code: [u8; 4],
    pub on: i32,
    pub off: i32,
    /// `None` when the class's ON handler, update hook or activation differs from the decoded shape.
    pub enable: Option<Enable>,
    /// `None` when either getter or its initialization is outside the decoded shape.
    pub tick: Option<TickTiming>,
    /// `None` when the class's candidate filter does not match a decoded negative-proof shape.
    pub negative_filter: Option<NegativeFilter>,
    /// Cooldown additive operand read from `CAbilityHeal`/`CAbilityNeutralHeal` `+0x42c` (`0xbed2f0`).
    pub cooldown_pad: Option<f32>,
    /// Minimum `life / max_life` ratio read from `CAbilityFaerieFire` (`0xc3ccd6`) / `CAbilityBloodlust` (`0xbfc78e`).
    pub min_life_ratio: Option<f32>,
}
#[derive(Clone, Debug)]
pub struct Rules {
    pub origin: AssetIdentity,
    pub image_sha256: Sha256Digest,
    pub classes: Vec<Class>,
    /// Every class sharing the ON handler whose group is nonzero: `(code, group)`.
    pub groups: Vec<([u8; 4], u32)>,
    /// Class code of the ability `UnitIgnoreAlarm` looks up. `None` when the source was not read
    /// from the image, so the natives refuse.
    pub alarm_code: Option<[u8; 4]>,
    /// Lower bound passed by CUnit's mana initialization; `None` when not admitted.
    pub mana_minimum: Option<f32>,
    /// Minimum ordinary repair duration (`0x41bb80` → `0x11b63a4`, `5.0f` in 1.29.2.9231).
    pub min_repair_time: Option<f32>,
    pub clock: Option<clock::Rules>,
    pub slow: Option<slow::Rules>,
}
/// Native class names whose getter, class ABI and OFF handler are read from the selected client.
const CLASS_NAMES: [&str; 33] = [
    "CAbilitySlow",
    "CAbilityInnerFire",
    "CAbilityHeal",
    "CAbilityRaiseDead",
    "CAbilityAutoDispelMagic",
    "CAbilityWeb",
    "CAbilityFaerieFire",
    "CAbilityRenew",
    "CAbilityBloodlust",
    "CAbilityFrostArmorAuto",
    "CAbilityRestoration",
    "CAbilityManaShield",
    "CAbilityImmolation",
    "CAbilityRepair",
    "CAbilityBlackArrow",
    "CAbilityCurse",
    "CAbilityManaBattery",
    "CAbilityNeutralHeal",
    "CAbilitySpellSteal",
    "CAbilityFlamingAttack",
    "CAbilityParasite",
    "CAbilityCarrionScarabs",
    "CAbilityPoisonArrows",
    "CAbilitySelfDestruct",
    "CAbilityFrenzy",
    "CAbilityFlamingArrows",
    "CAbilityVengeance",
    "CAbilityColdArrows",
    "CAbilityMeatLoad",
    "CAbilityIncinerateArrow",
    "CAbilityReplenish",
    "CAbilityReplenishLife",
    "CAbilityReplenishMana",
];
const SCANS_PER_CLASS: usize = 3;
/// One data scan for the vtables that share an ON handler.
const FAMILY_SCANS: usize = 1;
fn decode_heal_cooldown_pad(
    table: u32,
    read: &mut impl FnMut(u32, usize, bool) -> Result<Vec<u8>, String>,
) -> Result<f32, String> {
    // `CAbilityHeal` / `CAbilityNeutralHeal` slot `+0x42c` (`0xbed2f0`):
    // `+0x84: push <imm32>` supplies the `.data` float added to `Cool` (`0xbed374`).
    let slot_va = table
        .checked_add(0x42c)
        .ok_or("heal effect slot overflow")?;
    let effect_va = word(&read(slot_va, 4, false)?, 0)?;
    let b = read(effect_va, 0x90, true)?;
    shape(&b, 0x84, &[0x68])?;
    shape(&b, 0x89, &[0xff, 0x77, 0x50])?;
    let pad_va = word(&b, 0x85)?;
    let raw = read(pad_va, 4, false)?;
    let pad = f32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
    if !pad.is_finite() || pad < 0.0 {
        return Err("heal cooldown pad is not finite and non-negative".into());
    }
    Ok(pad)
}

fn decode_min_life_ratio(
    table: u32,
    read: &mut impl FnMut(u32, usize, bool) -> Result<Vec<u8>, String>,
) -> Result<f32, String> {
    // `CAbilityFaerieFire` (`0xc3cc90`) `+0x46: movss xmm0, [imm32]` (`0xc3ccd6`).
    // `CAbilityBloodlust`/`CAbilityFrenzy` (`0xbfc6a0`) `+0xee: movss xmm0, [imm32]` (`0xbfc78e`).
    let slot_va = table
        .checked_add(0x458)
        .ok_or("autocast filter slot overflow")?;
    let f458_va = word(&read(slot_va, 4, false)?, 0)?;
    for (offset, cmp_bytes) in [
        (0x46usize, &[0x0f, 0x2f, 0x45, 0x08][..]),
        (0xeeusize, &[0xf3, 0x0f, 0x10, 0x4d, 0x08][..]),
    ] {
        if let Ok(b) = read(f458_va, offset + 8 + cmp_bytes.len(), true)
            && shape(&b, offset, &[0xf3, 0x0f, 0x10, 0x05]).is_ok()
            && shape(&b, offset + 8, cmp_bytes).is_ok()
        {
            let ratio_va = word(&b, offset + 4)?;
            let raw = read(ratio_va, 4, false)?;
            let ratio = f32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
            if ratio.is_finite() && (0.0..=1.0).contains(&ratio) {
                return Ok(ratio);
            }
        }
    }
    Err("no decoded min_life_ratio operand".into())
}

fn decode_min_repair_time(
    read: &mut impl FnMut(u32, usize, bool) -> Result<Vec<u8>, String>,
) -> Result<f32, String> {
    // `0x41bb80`: `push <imm8>; push 0x11b63a4; call float_init` (ordinary repair time floor).
    let b = read(0x0041_bb80, 8, true)?;
    shape(&b, 0, &[0x6a])?;
    shape(&b, 2, &[0x68])?;
    shape(&b, 7, &[0xe8])?;
    if word(&b, 3)? != 0x011b_63a4 {
        return Err("repair time floor global differs".into());
    }
    let val = b[1];
    if val == 0 || val > 0x7f {
        return Err("repair time floor operand out of range".into());
    }
    Ok(f32::from(val))
}

fn word(b: &[u8], at: usize) -> Result<u32, String> {
    b.get(at..at + 4)
        .and_then(|s| s.try_into().ok())
        .map(u32::from_le_bytes)
        .ok_or_else(|| "autocast operand truncated".into())
}
fn shape(b: &[u8], at: usize, s: &[u8]) -> Result<(), String> {
    if b.get(at..at + s.len()) == Some(s) {
        Ok(())
    } else {
        Err(format!("autocast instruction differs at {at}"))
    }
}
fn unique(mut found: impl Iterator<Item = u32>) -> Result<u32, String> {
    let first = found.next().ok_or("autocast source anchor missing")?;
    if found.next().is_some() {
        return Err("autocast source anchor ambiguous".into());
    }
    Ok(first)
}
impl Rules {
    pub fn read(image: &[u8], origin: AssetIdentity) -> Result<Self, String> {
        if image.len() > 32 << 20 || sha256(image) != crate::menu_lighting::REVIEWED_IMAGE {
            return Err("autocast selected client differs".into());
        }
        let pe = Pe::parse(
            image,
            RuleInputBudget {
                image_bytes: 32 << 20,
                profile_bytes: 64 << 10,
                sections: 96,
            },
        )
        .map_err(|e| e.to_string())?;
        let mut read = |va, n, code| {
            pe.read_from(va, code)
                .map_err(|e| e.to_string())?
                .get(..n)
                .map(<[u8]>::to_vec)
                .ok_or_else(|| "autocast mapped window truncated".into())
        };
        let alarm_code = Self::alarm_code(&mut read)?;
        let slow = slow::Rules::read(&mut read)?;
        let mana_minimum = Self::mana_minimum(&mut read)?;
        let clock = clock::Rules::read(&mut read)?;
        let code: Vec<_> = pe.code_ranges().collect();
        // Executable operands can coincidentally contain a getter address; vtables are data.
        let data = pe
            .initialized_ranges()
            .filter(|(va, _)| !code.iter().any(|(start, _)| start == va))
            .collect();
        let mut rules = Self::decode(
            origin,
            sha256(image),
            code,
            data,
            // Each class scans the sections three times (name, getter, name slot); sections do not overlap.
            (CLASS_NAMES.len() * SCANS_PER_CLASS + FAMILY_SCANS) * image.len(),
            read,
        )?;
        rules.alarm_code = Some(alarm_code);
        rules.slow = Some(slow);
        rules.mana_minimum = Some(mana_minimum);
        rules.clock = Some(clock);
        Ok(rules)
    }
    fn mana_minimum(
        read: &mut impl FnMut(u32, usize, bool) -> Result<Vec<u8>, String>,
    ) -> Result<f32, String> {
        // CUnit binds its +1c0 mana proxy to Float::Init, whose fifth argument is the minimum.
        let ctor = read(0x675835, 10, true)?;
        shape(&ctor, 0, &[0xc7, 0x86, 0xc0, 0x01, 0, 0])?;
        let init_slot = word(&ctor, 6)?
            .checked_add(0x18)
            .ok_or("mana vtable overflow")?;
        let helper = word(&read(init_slot, 4, false)?, 0)?;
        let config = read(
            helper.checked_add(0x30).ok_or("mana helper overflow")?,
            0x61,
            true,
        )?;
        shape(&config, 0, &[0x8b, 0x45, 0x18, 0xff, 0x75, 0x20])?;
        shape(
            &config,
            0x14,
            &[0x8b, 0x10, 0x8b, 0x45, 0x1c, 0x89, 0x55, 0xe0],
        )?;
        shape(
            &config,
            0x4d,
            &[0x8d, 0x45, 0xd0, 0x50, 0x56, 0xff, 0x75, 0x08],
        )?;
        shape(&config, 0x5c, &[0xe8])?;
        if helper.wrapping_add(0x91).wrapping_add(word(&config, 0x5d)?) != 0x801c50 {
            return Err("mana descriptor forwarding changed".into());
        }
        let init = read(0x670a10, 40, true)?;
        shape(
            &init,
            0,
            &[0x8b, 0x86, 0xc0, 0x01, 0, 0, 0x8d, 0x8e, 0xc0, 0x01, 0, 0],
        )?;
        shape(&init, 12, &[0x6a, 0, 0x68])?;
        shape(&init, 19, &[0x68])?;
        shape(&init, 24, &[0x68])?;
        shape(&init, 37, &[0xff, 0x50, 0x18])?;
        // The descriptor's +10 lower bound becomes the resource's +80 clamp operand.
        let bounds = read(0x8c3ee9, 28, true)?;
        shape(
            &bounds,
            0,
            &[
                0x8b, 0x46, 0x10, 0x89, 0x45, 0xf8, 0x8b, 0x46, 0x14, 0x89, 0x45, 0xfc, 0x8d, 0x97,
                0x80, 0, 0, 0, 0x8b, 0x01, 0x8b, 0x49, 0x04, 0x89, 0x02, 0x89, 0x4a, 0x04,
            ],
        )?;
        shape(
            &read(0x8c47d0, 14, true)?,
            0,
            &[
                0xf3, 0x0f, 0x10, 0x83, 0x80, 0, 0, 0, 0x8d, 0xb3, 0x80, 0, 0, 0,
            ],
        )?;
        shape(&read(0x8c4817, 4, true)?, 0, &[0xf3, 0x0f, 0x10, 0x06])?;
        bootstrap_real(0x401300, word(&init, 20)?, read)
    }

    /// The class code `UnitIgnoreAlarm` (`0x4af2d0`) and `UnitIgnoreAlarmToggled` (`0x4af330`)
    /// pass to the unit's ability lookup (`0x6d6570`), read from the getter both call
    /// (`0xb167f0`), after checking that each sets, clears or reads state bit `0x80`.
    fn alarm_code(
        read: &mut impl FnMut(u32, usize, bool) -> Result<Vec<u8>, String>,
    ) -> Result<[u8; 4], String> {
        let mut code = None;
        for lookup in [ALARM_SET_LOOKUP, ALARM_QUERY_LOOKUP] {
            let b = read(lookup, 13, true)?;
            shape(&b, 0, &[0x6a, 1, 0x6a, 1, 0x6a, 0, 0x6a, 0, 0xe8])?;
            let getter = lookup.wrapping_add(13).wrapping_add(word(&b, 9)?);
            let g = read(getter, 6, true)?;
            shape(&g, 0, &[0xb8])?;
            shape(&g, 5, &[0xc3])?;
            let found = word(&g, 1)?.to_be_bytes();
            if !found.iter().all(u8::is_ascii_alphanumeric)
                || code.replace(found).is_some_and(|old| old != found)
            {
                return Err("autocast alarm class code differs between its natives".into());
            }
        }
        for (va, bytes) in [
            (ALARM_SET_BIT, &[0x81, 0x48, 0x20, 0x80, 0, 0, 0][..]),
            (ALARM_CLEAR_BIT, &[0x81, 0x60, 0x20, 0x7f, 0xff, 0xff, 0xff]),
            (
                ALARM_READ_BIT,
                &[0x8b, 0x40, 0x20, 0xc1, 0xe8, 0x07, 0x83, 0xe0, 0x01],
            ),
        ] {
            shape(&read(va, bytes.len(), true)?, 0, bytes)?;
        }
        code.ok_or_else(|| "autocast alarm class code missing".into())
    }
    fn decode(
        origin: AssetIdentity,
        image_sha256: Sha256Digest,
        code: Vec<(u32, &[u8])>,
        data: Vec<(u32, &[u8])>,
        mut work: usize,
        mut read: impl FnMut(u32, usize, bool) -> Result<Vec<u8>, String>,
    ) -> Result<Self, String> {
        let mut find =
            |ranges: &[(u32, &[u8])], needle: &[u8], aligned: bool| -> Result<u32, String> {
                let mut matches = Vec::new();
                for &(va, b) in ranges {
                    work = work
                        .checked_sub(b.len())
                        .ok_or("autocast scan work exhausted")?;
                    for i in occurrences(b, needle) {
                        let found = va
                            .checked_add(i.try_into().map_err(|_| "autocast offset overflow")?)
                            .ok_or("autocast address overflow")?;
                        if aligned && !found.is_multiple_of(4) {
                            continue;
                        }
                        if matches.len() == 2 {
                            return Err("autocast source anchor ambiguous".into());
                        }
                        matches.push(found);
                    }
                }
                unique(matches.into_iter())
            };
        let mut classes = Vec::new();
        let mut shared: Vec<EnableDecode> = Vec::new();
        for name in CLASS_NAMES {
            let name_va = find(&data, format!("{name}\0").as_bytes(), false)?;
            let mut getter = vec![0xb8];
            getter.extend(name_va.to_le_bytes());
            getter.push(0xc3);
            let getter_va = find(&code, &getter, false)?;
            // Vtable pointer slots are 4-byte aligned in x86 `.rdata`; unaligned byte coincidences
            // inside non-vtable data (e.g. `CAbilitySelfDestruct`) are not vtable slots.
            let name_slot = find(&data, &getter_va.to_le_bytes(), true)?;
            // Reviewed x86 class ABI: name slot, code slot and immediate on/off virtuals.
            let table = name_slot
                .checked_sub(0x58)
                .ok_or("autocast vtable underflow")?;
            let vtable = read(table, 0x350, false)?;
            let mut constant = |slot: usize| -> Result<u32, String> {
                let f = word(&vtable, slot)?;
                let b = read(f, 6, true)?;
                shape(&b, 0, &[0xb8])?;
                shape(&b, 5, &[0xc3])?;
                word(&b, 1)
            };
            let class = Class {
                code: constant(0x1c)?.to_be_bytes(),
                on: constant(0x310)? as i32,
                off: constant(0x320)? as i32,
                enable: None,
                tick: None,
                negative_filter: None,
                cooldown_pad: None,
                min_life_ratio: None,
            };
            if !class.code.iter().all(u8::is_ascii_alphanumeric)
                || class.on == 0
                || class.off == 0
                || class.on == class.off
            {
                return Err("autocast class/order relationship invalid".into());
            }
            let wrapper = read(word(&vtable, 0x33c)?, 11, true)?;
            shape(&wrapper, 0, &[0x8b, 0x01, 0xff, 0x90])?;
            shape(&wrapper, 8, &[0xc2, 0x04, 0x00])?;
            let off_slot =
                usize::try_from(word(&wrapper, 4)?).map_err(|_| "autocast off slot overflow")?;
            if off_slot % 4 != 0 || off_slot + 4 > vtable.len() {
                return Err("autocast off slot outside class".into());
            }
            let off = read(word(&vtable, off_slot)?, 142, true)?;
            shape(&off, 0, &[0x56, 0x8b, 0xf1, 0x57, 0x8b, 0x7e])?;
            shape(&off, 47, &[0xf6, 0x46])?;
            shape(&off, 51, &[0x74])?;
            shape(&off, 53, &[0x81, 0x66])?;
            if usize::from(off[52]) + 53 != 139 {
                return Err("autocast repeated OFF branch differs".into());
            }
            let field = off[49];
            let mask = off[50];
            if mask == 0
                || !mask.is_power_of_two()
                || off[55] != field
                || word(&off, 56)? != !u32::from(mask)
            {
                return Err("autocast OFF does not clear its tested state bit".into());
            }
            shape(&off, 60, &[0x8b, 0xce, 0x8b, 0x06, 0xff, 0x90])?;
            shape(&off, 139, &[0x5f, 0x5e, 0xc3])?;
            if classes
                .iter()
                .any(|c: &Class| c.code == class.code || c.on == class.on || c.off == class.off)
            {
                return Err("autocast class/order collision".into());
            }
            // An ON handler that differs from the decoded shape leaves ON refused for this class.
            let enable = Self::decode_enable(&vtable, table, field, mask, &mut read).ok();
            classes.push(Class {
                enable: enable.map(|e| e.enable),
                tick: TickTiming::read(table, &mut read).ok(),
                negative_filter: NegativeFilter::read(table, &mut read).ok(),
                cooldown_pad: decode_heal_cooldown_pad(table, &mut read).ok(),
                min_life_ratio: decode_min_life_ratio(table, &mut read).ok(),
                ..class
            });
            if let Some(e) = enable
                && !shared.iter().any(|s| s.handler == e.handler)
            {
                shared.push(e);
            }
        }
        let mut groups: Vec<([u8; 4], u32)> = Vec::new();
        for shared in shared {
            let needle = shared.handler.to_le_bytes();
            for &(va, bytes) in &data {
                work = work
                    .checked_sub(bytes.len())
                    .ok_or("autocast scan work exhausted")?;
                for i in occurrences(bytes, &needle) {
                    let slot = va
                        .checked_add(i.try_into().map_err(|_| "autocast offset overflow")?)
                        .ok_or("autocast address overflow")?;
                    if slot % 4 != 0 {
                        continue;
                    }
                    let Some(table) = slot.checked_sub(shared.on_slot) else {
                        continue;
                    };
                    let Some((code, group)) = Self::family_member(table, shared, &mut read)? else {
                        continue;
                    };
                    match groups.iter().find(|(c, _)| *c == code) {
                        Some(&(_, known)) if known != group => {
                            return Err("autocast class code has two groups".into());
                        }
                        Some(_) => {}
                        None if group != 0 => groups.push((code, group)),
                        None => {}
                    }
                }
            }
        }
        Ok(Self {
            origin,
            image_sha256,
            classes,
            groups,
            alarm_code: None,
            mana_minimum: None,
            min_repair_time: decode_min_repair_time(&mut read).ok(),
            clock: None,
            slow: None,
        })
    }
    /// Decodes the shared ON handler, its update hook and the timer the activation arms.
    fn decode_enable(
        vtable: &[u8],
        table: u32,
        field: u8,
        mask: u8,
        read: &mut impl FnMut(u32, usize, bool) -> Result<Vec<u8>, String>,
    ) -> Result<EnableDecode, String> {
        let wrapper = read(word(vtable, ON_WRAPPER_SLOT)?, 11, true)?;
        shape(&wrapper, 0, &[0x8b, 0x01, 0xff, 0x90])?;
        shape(&wrapper, 8, &[0xc2, 0x04, 0x00])?;
        let on_slot = slot_index(word(&wrapper, 4)?, vtable.len())?;
        let handler = word(vtable, on_slot)?;
        let on = read(handler, ON_HANDLER_BYTES, true)?;
        // test [this+state], bit; or [this+state], bit; call [group]; tail jmp [hook].
        shape(&on, 47, &[0xf6, 0x46, field, mask])?;
        shape(&on, 113, &[0x81, 0x4e, field, mask, 0, 0, 0])?;
        shape(&on, 79, &[0xff, 0x90])?;
        shape(&on, 133, &[0xff, 0xa0])?;
        let group_slot = slot_index(word(&on, 81)?, vtable.len())?;
        let hook_slot = slot_index(word(&on, 135)?, vtable.len())?;
        let group = group_of(&read(word(vtable, group_slot)?, 6, true)?)?;
        // The hook jumps to the update routine, which arms the activation virtual.
        let hook_va = word(vtable, hook_slot)?;
        let hook = read(hook_va, 5, true)?;
        shape(&hook, 0, &[0xe9])?;
        let update_va = hook_va.wrapping_add(5).wrapping_add(word(&hook, 1)?);
        let update = read(update_va, 61, true)?;
        shape(&update, 0, &[0x83, 0x79, 0x3c, 0x00])?;
        shape(&update, 16, &[0xa8])?;
        if update[17] & mask == 0 {
            return Err("autocast update does not test the ON state bit".into());
        }
        shape(&update, 46, &[0x81, 0x49, field])?;
        shape(&update, 53, &[0x8b, 0x01, 0xff, 0x90])?;
        let activate_slot =
            usize::try_from(word(&update, 57)?).map_err(|_| "autocast activation slot overflow")?;
        if activate_slot % 4 != 0 {
            return Err("autocast activation slot unaligned".into());
        }
        let activate_va = word(
            &read(
                table
                    .checked_add(activate_slot as u32)
                    .ok_or("autocast activation slot overflow")?,
                4,
                false,
            )?,
            0,
        )?;
        let activate = read(activate_va, 24, true)?;
        shape(&activate, 0, &[0xf7, 0x41, field])?;
        shape(&activate, 9, &[0x6a, 0, 0x6a, 0, 0x51, 0x68])?;
        shape(&activate, 19, &[0x68])?;
        let delay = f32::from_bits(word(&read(word(&activate, 20)?, 4, false)?, 0)?);
        if !delay.is_finite() || delay <= 0. {
            return Err("autocast first tick delay invalid".into());
        }
        Ok(EnableDecode {
            enable: Enable {
                group,
                first_tick: delay,
            },
            handler,
            on_slot: on_slot as u32,
            group_slot,
        })
    }
    /// The code and group of a class vtable that shares `shared`'s ON handler, or `None` when
    /// the candidate is not a class table.
    fn family_member(
        table: u32,
        shared: EnableDecode,
        read: &mut impl FnMut(u32, usize, bool) -> Result<Vec<u8>, String>,
    ) -> Result<Option<([u8; 4], u32)>, String> {
        let Some(code) = slot_function(read, table, CODE_SLOT, 6) else {
            return Ok(None);
        };
        if shape(&code, 0, &[0xb8]).is_err() || shape(&code, 5, &[0xc3]).is_err() {
            return Ok(None);
        }
        let code = word(&code, 1)?.to_be_bytes();
        if !code.iter().all(u8::is_ascii_alphanumeric) {
            return Ok(None);
        }
        let group = slot_function(read, table, shared.group_slot as u32, 6)
            .ok_or("autocast group slot unreadable")?;
        Ok(Some((code, group_of(&group)?)))
    }
}
impl NegativeFilter {
    fn call_target(b: &[u8], base: u32, at: usize) -> Result<u32, String> {
        shape(b, at, &[0xe8])?;
        Ok(base
            .wrapping_add(at as u32 + 5)
            .wrapping_add(word(b, at + 1)?))
    }

    fn slot_va(
        table: u32,
        slot: u32,
        read: &mut impl FnMut(u32, usize, bool) -> Result<Vec<u8>, String>,
    ) -> Result<u32, String> {
        let addr = table
            .checked_add(slot)
            .ok_or("autocast filter slot overflow")?;
        word(&read(addr, 4, false)?, 0)
    }

    pub(crate) fn read(
        table: u32,
        read: &mut impl FnMut(u32, usize, bool) -> Result<Vec<u8>, String>,
    ) -> Result<Self, String> {
        // Common outer periodic filter `+0x454` must gate through `+0x3f4` and pass arg2=0 to `+0x458`.
        let outer_va = Self::slot_va(table, 0x454, read)?;
        let outer = read(outer_va, 0x78, true)?;
        shape(&outer, 0x3d, &[0xff, 0x90, 0xf4, 0x03, 0, 0])?;
        shape(
            &outer,
            0x6f,
            &[0x6a, 0x00, 0x56, 0xff, 0x90, 0x58, 0x04, 0, 0],
        )?;
        // Shared `+0x3f4` must forward unit candidates to `+0x3f8`.
        let cast_check_va = Self::slot_va(table, 0x3f4, read)?;
        let cast_check = read(cast_check_va.wrapping_add(0x230), 6, true)?;
        shape(&cast_check, 0, &[0xff, 0x90, 0xf8, 0x03, 0, 0])?;

        let f458_va = Self::slot_va(table, 0x458, read)?;
        let f458_head = read(f458_va, 5, true)?;
        if f458_head == [0x33, 0xc0, 0xc2, 0x08, 0x00] {
            return Ok(Self::NeverSelects);
        }
        if let Ok(filter) = Self::decode_reactive_only(f458_va, read) {
            return Ok(filter);
        }
        let f3f8_va = Self::slot_va(table, 0x3f8, read)?;
        if let Ok(filter) = Self::decode_wounded_unit(f3f8_va, read) {
            return Ok(filter);
        }
        if let Ok(filter) = Self::decode_corpse_target(f3f8_va, read) {
            return Ok(filter);
        }
        if let Ok(filter) = Self::decode_attacking_unit(f458_va, read) {
            return Ok(filter);
        }
        if let Ok(filter) = Self::decode_air_unit(f3f8_va, f458_va, read) {
            return Ok(filter);
        }
        if let Ok(filter) = Self::decode_dispellable_buff(f458_va, read) {
            return Ok(filter);
        }
        if let Ok(filter) = Self::decode_parasite_target(f3f8_va, f458_va, read) {
            return Ok(filter);
        }
        Err("autocast candidate filter does not match a decoded negative-proof shape".into())
    }

    fn decode_parasite_target(
        f3f8_va: u32,
        f458_va: u32,
        read: &mut impl FnMut(u32, usize, bool) -> Result<Vec<u8>, String>,
    ) -> Result<Self, String> {
        // Parasite `+0x3f8` (`0xc99e70`): rejects `[target+0x454] & 4` with error `0x9f`.
        let f3f8 = read(f3f8_va, 0x1e, true)?;
        shape(&f3f8, 0x06, &[0x8a, 0x80, 0x54, 0x04, 0, 0, 0x24, 0x04])?;
        shape(&f3f8, 0x15, &[0x25, 0x9f, 0, 0, 0])?;
        // Parasite `+0x458` (`0xc99e20`): calls `0xb9ca70`, `0x6d6570('BNpa')`, and `0xbb8630`.
        let b = read(f458_va, 0x4b, true)?;
        if Self::call_target(&b, f458_va, 0x0e)? != 0xb9ca70
            || Self::call_target(&b, f458_va, 0x2e)? != 0x6d6570
            || Self::call_target(&b, f458_va, 0x3a)? != 0xbb8630
        {
            return Err("parasite autocast filter helpers differ".into());
        }
        shape(&b, 0x27, &[0x68])?;
        if word(&b, 0x28)?.to_be_bytes() != *b"BNpa" {
            return Err("parasite buff code differs".into());
        }
        Ok(Self::ParasiteTarget)
    }

    fn decode_air_unit(
        f3f8_va: u32,
        f458_va: u32,
        read: &mut impl FnMut(u32, usize, bool) -> Result<Vec<u8>, String>,
    ) -> Result<Self, String> {
        // Web `+0x3f8` (`0xc19830`): rejects units without `CAbilityMove` (`[unit+0x3f8] == 0`).
        let f3f8 = read(f3f8_va, 0x1a, true)?;
        shape(
            &f3f8,
            0x0d,
            &[0x39, 0x81, 0xf8, 0x03, 0, 0, 0x0f, 0x44, 0xc2],
        )?;
        // Web `+0x458` (`0xc197f0`): calls `0xb9ca70`, `0x6d7e90`, and `0x6d7e30`.
        let b = read(f458_va, 0x37, true)?;
        if Self::call_target(&b, f458_va, 0x0b)? != 0xb9ca70
            || Self::call_target(&b, f458_va, 0x1d)? != 0x6d7e90
            || Self::call_target(&b, f458_va, 0x28)? != 0x6d7e30
        {
            return Err("web autocast filter helpers differ".into());
        }
        shape(&b, 0x2d, &[0xf7, 0xd8, 0x5e, 0x1b, 0xc0, 0x40])?;
        Ok(Self::AirUnit)
    }

    fn decode_dispellable_buff(
        f458_va: u32,
        read: &mut impl FnMut(u32, usize, bool) -> Result<Vec<u8>, String>,
    ) -> Result<Self, String> {
        // Abolish Magic `+0x458` (`0xb9f8c0`): calls `0xb9ca70`, `0x69df20`, and `0x6d76a0`.
        if let Ok(b) = read(f458_va, 0xb8, true)
            && Self::call_target(&b, f458_va, 0x0e) == Ok(0xb9ca70)
            && Self::call_target(&b, f458_va, 0x54) == Ok(0x69df20)
            && Self::call_target(&b, f458_va, 0xaf) == Ok(0x6d76a0)
            && shape(&b, 0xa9, &[0x6a, 0x01, 0x6a, 0x00, 0x8b, 0xcf, 0xe8]).is_ok()
        {
            return Ok(Self::DispellableBuff);
        }
        // Spell Steal (`Asps`, `+0x458` `0xbf8400`): calls `0xb9ca70` then `0xbf9040` -> `0x6d77e0`.
        let b = read(f458_va, 0x29, true)?;
        if Self::call_target(&b, f458_va, 0x0c)? != 0xb9ca70 {
            return Err("spell steal autocast base filter differs".into());
        }
        let helper_va = Self::call_target(&b, f458_va, 0x1f)?;
        let helper = read(helper_va, 0x70, true)?;
        if Self::call_target(&helper, helper_va, 0x6b)? != 0x6d77e0 {
            return Err("spell steal buff-list helper differs".into());
        }
        Ok(Self::DispellableBuff)
    }

    fn decode_reactive_only(
        f458_va: u32,
        read: &mut impl FnMut(u32, usize, bool) -> Result<Vec<u8>, String>,
    ) -> Result<Self, String> {
        let b = read(f458_va, 0x4a, true)?;
        shape(&b, 0x04, &[0x8b, 0x5d, 0x0c])?;
        shape(&b, 0x19, &[0x5f, 0x5e, 0x33, 0xc0, 0x5b, 0x5d, 0xc2])?;
        shape(&b, 0x46, &[0x85, 0xdb, 0x74, 0xcf])?;
        Ok(Self::ReactiveOnly)
    }

    fn decode_wounded_unit(
        f3f8_va: u32,
        read: &mut impl FnMut(u32, usize, bool) -> Result<Vec<u8>, String>,
    ) -> Result<Self, String> {
        // Heal / NeutralHeal `+0x3f8` (`0xbed0c0`): max_life - life < [0x112d810] -> reject (0x1c).
        if let Ok(b) = read(f3f8_va, 0x7c, true)
            && shape(&b, 0x46, &[0xff, 0x90, 0x2c, 0x01, 0, 0]).is_ok()
            && shape(&b, 0x55, &[0xff, 0x90, 0x30, 0x01, 0, 0]).is_ok()
            && Self::call_target(&b, f3f8_va, 0x60) == Ok(0x9a00b0)
            && shape(&b, 0x65, &[0xf3, 0x0f, 0x10, 0x05]).is_ok()
            && shape(&b, 0x70, &[0x0f, 0x2f, 0x45, 0xfc, 0x76, 0x0d]).is_ok()
            && shape(&b, 0x77, &[0xb8, 0x1c, 0, 0, 0]).is_ok()
        {
            let threshold = bootstrap_real(0x401460, word(&b, 0x69)?, read)?;
            if threshold.is_finite() && threshold > 0.0 {
                return Ok(Self::WoundedUnit {
                    threshold,
                    skip_under_construction: false,
                    reject_dead: false,
                });
            }
        }
        // Repair / Restoration `+0x3f8` (`0xbb57a0`), or Renew (`0xbb68c0`) delegating to it at `+0x66`.
        let repair_va = if let Ok(tail) = read(f3f8_va.wrapping_add(0x66), 5, true)
            && let Ok(target) = Self::call_target(&tail, f3f8_va.wrapping_add(0x66), 0)
            && Self::matches_repair_wounded(target, read).is_ok()
        {
            target
        } else {
            f3f8_va
        };
        let threshold = Self::matches_repair_wounded(repair_va, read)?;
        Ok(Self::WoundedUnit {
            threshold,
            skip_under_construction: true,
            reject_dead: true,
        })
    }

    fn matches_repair_wounded(
        va: u32,
        read: &mut impl FnMut(u32, usize, bool) -> Result<Vec<u8>, String>,
    ) -> Result<f32, String> {
        let b = read(va, 0x91, true)?;
        shape(&b, 0x10, &[0xf7, 0x87, 0x64, 0x01, 0, 0, 0, 0x01, 0, 0])?;
        shape(&b, 0x32, &[0xff, 0x90, 0x2c, 0x01, 0, 0])?;
        shape(&b, 0x41, &[0xff, 0x90, 0x30, 0x01, 0, 0])?;
        if Self::call_target(&b, va, 0x4c)? != 0x9a00b0 {
            return Err("repair wounded subtraction differs".into());
        }
        let abnp_getter = Self::call_target(&b, va, 0x5c)?;
        let abnp = read(abnp_getter, 6, true)?;
        shape(&abnp, 0, &[0xb8])?;
        shape(&abnp, 5, &[0xc3])?;
        if word(&abnp, 1)?.to_be_bytes() != *b"ABnP" {
            return Err("repair build-in-progress ability code differs".into());
        }
        shape(&b, 0x7c, &[0xf3, 0x0f, 0x10, 0x05])?;
        shape(&b, 0x84, &[0x0f, 0x2f, 0x45, 0xf4, 0x76, 0x0e])?;
        shape(&b, 0x8c, &[0xb8, 0x1e, 0, 0, 0])?;
        let threshold = bootstrap_real(0x401460, word(&b, 0x80)?, read)?;
        if !threshold.is_finite() || threshold <= 0.0 {
            return Err("repair wounded threshold invalid".into());
        }
        Ok(threshold)
    }

    fn decode_corpse_target(
        f3f8_va: u32,
        read: &mut impl FnMut(u32, usize, bool) -> Result<Vec<u8>, String>,
    ) -> Result<Self, String> {
        let b = read(f3f8_va, 0x7a, true)?;
        shape(
            &b,
            0x47,
            &[
                0x8b, 0x83, 0x64, 0x01, 0, 0, 0xa9, 0, 0x01, 0, 0, 0x74, 0x17,
            ],
        )?;
        if Self::call_target(&b, f3f8_va, 0x75)? != 0xb980e0 {
            return Err("corpse cargo helper differs".into());
        }
        Ok(Self::CorpseTarget)
    }

    fn decode_attacking_unit(
        f458_va: u32,
        read: &mut impl FnMut(u32, usize, bool) -> Result<Vec<u8>, String>,
    ) -> Result<Self, String> {
        // Slow (`0xbf7c20`): DataC == empty_data -> attack target + help_response.
        if let Ok(gate) = read(f458_va.wrapping_add(0x9c), 0x3b, true)
            && shape(
                &gate,
                0,
                &[0xff, 0x77, 0x50, 0x8d, 0x45, 0x08, 0x8b, 0xcf, 0x50],
            )
            .is_ok()
            && shape(&gate, 14, &[0xf3, 0x0f, 0x10, 0x00, 0x0f, 0x2e, 0x05]).is_ok()
            && shape(&gate, 25, &[0x9f, 0xf6, 0xc4, 0x44, 0x7a, 0x5a, 0x8b, 0xce]).is_ok()
            && Self::call_target(&gate, f458_va.wrapping_add(0x9c), 33) == Ok(0x67ea50)
            && shape(
                &gate,
                38,
                &[
                    0x85, 0xc0, 0x74, 0x70, 0x8b, 0x8e, 0xf4, 0x03, 0, 0, 0x83, 0xc1, 0x70,
                ],
            )
            .is_ok()
        {
            let numeric = Self::call_target(&gate, f458_va.wrapping_add(0x9c), 9)?;
            let zero = word(&gate, 21)?;
            let (col, empty) =
                slow::Rules::decode_ranked_data_column(read, numeric, zero, 0x6ad1e5)?;
            let rel = read(f458_va.wrapping_add(0xf9), 16, true)?;
            shape(
                &rel,
                0,
                &[0x8b, 0x01, 0xff, 0x90, 0xec, 0, 0, 0, 0x50, 0x8b, 0xcb],
            )?;
            let helper = Self::call_target(&rel, f458_va.wrapping_add(0xf9), 11)?;
            let kind = slow::Rules::decode_alliance_kind(read, helper)?;
            return Ok(Self::AttackingUnit {
                data_gate: Some((col, empty)),
                help_response_alliance: Some(kind),
            });
        }
        // Faerie Fire (`0xc3cc90`): DataB == empty_data -> attack target + help_response.
        if let Ok(gate) = read(f458_va.wrapping_add(0x58), 0x83, true)
            && shape(
                &gate,
                0,
                &[0xff, 0x73, 0x50, 0x8d, 0x45, 0x08, 0x8b, 0xcb, 0x50],
            )
            .is_ok()
            && shape(&gate, 14, &[0xf3, 0x0f, 0x10, 0x00, 0x0f, 0x2e, 0x05]).is_ok()
            && shape(&gate, 25, &[0x9f, 0xf6, 0xc4, 0x44, 0x7a, 0x77, 0x8b, 0xcf]).is_ok()
            && Self::call_target(&gate, f458_va.wrapping_add(0x58), 33) == Ok(0x67ea50)
            && shape(
                &gate,
                0x2e,
                &[0x8b, 0x8f, 0xf4, 0x03, 0, 0, 0x83, 0xc1, 0x70],
            )
            .is_ok()
        {
            let numeric = Self::call_target(&gate, f458_va.wrapping_add(0x58), 9)?;
            let zero = word(&gate, 21)?;
            let (col, empty) =
                slow::Rules::decode_ranked_data_column(read, numeric, zero, 0x6ad1b6)?;
            let helper = Self::call_target(&gate, f458_va.wrapping_add(0x58), 0x7e)?;
            let kind = slow::Rules::decode_alliance_kind(read, helper)?;
            return Ok(Self::AttackingUnit {
                data_gate: Some((col, empty)),
                help_response_alliance: Some(kind),
            });
        }
        // Curse (`0xc497a0`): unconditional attack target + help_response.
        if let Ok(b) = read(f458_va.wrapping_add(0x51), 0x5a, true)
            && shape(
                &b,
                0,
                &[0x8b, 0x87, 0xf4, 0x03, 0, 0, 0x85, 0xc0, 0x74, 0xe0],
            )
            .is_ok()
            && shape(&b, 0x0a, &[0x8d, 0x48, 0x70]).is_ok()
            && shape(&b, 0x33, &[0x85, 0xf6, 0x74, 0x4a]).is_ok()
        {
            let helper = Self::call_target(&b, f458_va.wrapping_add(0x51), 0x55)?;
            let kind = slow::Rules::decode_alliance_kind(read, helper)?;
            return Ok(Self::AttackingUnit {
                data_gate: None,
                help_response_alliance: Some(kind),
            });
        }
        // Bloodlust / Frenzy (`0xbfc6a0`): unconditional attack target.
        if let Ok(b) = read(f458_va.wrapping_add(0xa0), 0x37, true)
            && shape(
                &b,
                0,
                &[0x8b, 0x86, 0xf4, 0x03, 0, 0, 0x85, 0xc0, 0x74, 0x8e],
            )
            .is_ok()
            && shape(&b, 0x0a, &[0x8d, 0x48, 0x70]).is_ok()
            && shape(&b, 0x33, &[0x85, 0xc9, 0x74, 0x6b]).is_ok()
        {
            return Ok(Self::AttackingUnit {
                data_gate: None,
                help_response_alliance: None,
            });
        }
        // Inner Fire (`0xbf1000`): unconditional attack target.
        if let Ok(b) = read(f458_va.wrapping_add(0x88), 0x4e, true)
            && shape(
                &b,
                0,
                &[0x8b, 0x9e, 0xf4, 0x03, 0, 0, 0x85, 0xdb, 0x74, 0xa8],
            )
            .is_ok()
            && shape(&b, 0x20, &[0x8d, 0x4b, 0x70]).is_ok()
            && shape(&b, 0x46, &[0x85, 0xc9, 0x0f, 0x84, 0xb3, 0, 0, 0]).is_ok()
        {
            return Ok(Self::AttackingUnit {
                data_gate: None,
                help_response_alliance: None,
            });
        }
        Err("attacking-unit filter shape differs".into())
    }
}

impl TickTiming {
    fn read(
        table: u32,
        read: &mut impl FnMut(u32, usize, bool) -> Result<Vec<u8>, String>,
    ) -> Result<Self, String> {
        Ok(Self {
            retry: Self::delay(table, 0x470, 0x4015c0, read)?,
            minimum_after_cast: Self::delay(table, 0x474, 0x401460, read)?,
        })
    }

    fn delay(
        table: u32,
        slot: u32,
        initializer: u32,
        read: &mut impl FnMut(u32, usize, bool) -> Result<Vec<u8>, String>,
    ) -> Result<f32, String> {
        let getter =
            slot_function(read, table, slot, 18).ok_or("autocast tick delay getter unreadable")?;
        shape(
            &getter,
            0,
            &[0x55, 0x8b, 0xec, 0x8b, 0x45, 0x08, 0x8b, 0x0d],
        )?;
        shape(&getter, 12, &[0x89, 0x08, 0x5d, 0xc2, 0x04, 0x00])?;
        let delay = bootstrap_real(initializer, word(&getter, 8)?, read)?;
        if !delay.is_finite() || delay <= 0. {
            return Err("autocast tick delay must be finite and positive".into());
        }
        Ok(delay)
    }
}

fn bootstrap_real(
    initializer: u32,
    global: u32,
    read: &mut impl FnMut(u32, usize, bool) -> Result<Vec<u8>, String>,
) -> Result<f32, String> {
    let prefix = read(initializer, 2, true)?;
    let immediate_bytes = match prefix.first() {
        Some(0x6a) => 2,
        Some(0x68) => 5,
        _ => return Err("autocast real initializer operand changed".into()),
    };
    let init = read(initializer, immediate_bytes + 14, true)?;
    shape(&init, immediate_bytes, &[0x68])?;
    shape(&init, immediate_bytes + 5, &[0xe8])?;
    shape(&init, immediate_bytes + 10, &[0x83, 0xc4, 0x08, 0xc3])?;
    if global != word(&init, immediate_bytes + 1)?
        || initializer
            .wrapping_add(immediate_bytes as u32 + 10)
            .wrapping_add(word(&init, immediate_bytes + 6)?)
            != 0x9a1620
    {
        return Err("autocast real initialization differs".into());
    }
    let operand = if immediate_bytes == 2 {
        i32::from(init[1] as i8)
    } else {
        word(&init, 1)? as i32
    };
    crate::script_random::real::from_i32(operand)
        .map(f32::from_bits)
        .map_err(|e| format!("autocast real initialization conversion: {e}"))
}

/// The first `len` code bytes of the function a class table's `slot` points to.
fn slot_function(
    read: &mut impl FnMut(u32, usize, bool) -> Result<Vec<u8>, String>,
    table: u32,
    slot: u32,
    len: usize,
) -> Option<Vec<u8>> {
    let target = word(&read(table.checked_add(slot)?, 4, false).ok()?, 0).ok()?;
    read(target, len, true).ok()
}
/// Decoded ON behaviour shared by a family of class vtables.
#[derive(Clone, Copy)]
struct EnableDecode {
    enable: Enable,
    handler: u32,
    on_slot: u32,
    group_slot: usize,
}
/// Where `UnitIgnoreAlarm` and `UnitIgnoreAlarmToggled` push the lookup arguments and call the
/// class-code getter, and the instructions that set, clear and read the ignore bit.
const ALARM_SET_LOOKUP: u32 = 0x4af2ea;
const ALARM_QUERY_LOOKUP: u32 = 0x4af34a;
const ALARM_SET_BIT: u32 = 0x4af309;
const ALARM_CLEAR_BIT: u32 = 0x4af318;
const ALARM_READ_BIT: u32 = 0x4af363;
/// Class-code getter slot of the reviewed class ABI.
const CODE_SLOT: u32 = 0x1c;
/// Wrapper slot that forwards to the ON handler (the OFF wrapper is at 0x33c).
const ON_WRAPPER_SLOT: usize = 0x338;
/// Bytes of the ON handler read: through its tail `jmp [hook]`.
const ON_HANDLER_BYTES: usize = 139;
/// `mov eax, imm32; ret` or `xor eax, eax; ret`.
fn group_of(b: &[u8]) -> Result<u32, String> {
    if b.get(..3) == Some(&[0x33, 0xc0, 0xc3]) {
        return Ok(0);
    }
    shape(b, 0, &[0xb8])?;
    shape(b, 5, &[0xc3])?;
    word(b, 1)
}
fn slot_index(operand: u32, vtable_len: usize) -> Result<usize, String> {
    let slot = usize::try_from(operand).map_err(|_| "autocast slot overflow")?;
    if slot % 4 != 0 || slot + 4 > vtable_len {
        return Err("autocast slot outside class".into());
    }
    Ok(slot)
}

#[cfg(test)]
#[path = "autocast_rules_tests.rs"]
mod tests;

//! Source-bound activity identifiers; execution lives on the existing unit arena.
use crate::{
    camera_margins::SourceWindow,
    neutral_player::{RuleInputBudget, Sha256Digest, sha256},
    neutral_rule_input::Pe,
    order_registry::Registry,
    scripts::AssetIdentity,
};

#[path = "unit_heading.rs"]
pub mod heading;

#[derive(Clone, Debug)]
pub struct Binding {
    pub origin: AssetIdentity,
    pub image_sha256: Sha256Digest,
    pub hold: SourceWindow,
    pub stop: SourceWindow,
    pub movement: SourceWindow,
    pub patrol: SourceWindow,
}

#[derive(Clone, Debug)]
pub struct Rules {
    pub(crate) binding: Binding,
    pub(crate) hold: i32,
    pub(crate) stop: i32,
    pub(crate) movement: i32,
    pub(crate) patrol: i32,
    /// Internal `CAbilityMove` patrol-leg sub-order (`0xd0017` on 1.29.2.9231) returned by
    /// `GetUnitCurrentOrder` (`0x4973a0`) while patrolling (`0xb68f9a`/`0xb69239`/`0xb6a567`).
    pub(crate) patrol_leg: Option<i32>,
    /// `AImove` order (`0xd0014`) and defensive captain `0xd01aa` watch radius (`400.0f` from
    /// `0x416260`) used by `0xac8de0` -> `0xacc1b0` when a moving squad member leaves range.
    pub(crate) ai_move: Option<(i32, f32)>,
    pub(crate) follow: Option<FollowRules>,
    pub(crate) move_speed: Option<pcx_objects::editor::misc::MoveSpeedLimits>,
    /// `Misc/AgiMoveBonus` (a missing key reads 0), read with the move speed limits.
    pub(crate) agi_move_bonus: Option<f32>,
    pub(crate) heading: Option<heading::Rules>,
}

#[derive(Clone, Debug)]
pub struct FollowRules {
    pub range: f32,
    pub structure_range: f32,
    pub sources: Vec<(String, Sha256Digest)>,
}

impl Rules {
    pub fn read(
        image: &[u8],
        binding: Binding,
        registry: &Registry,
        budget: RuleInputBudget,
    ) -> Result<Self, String> {
        let fail = |reason: &str| format!("unit activity {}: {reason}", binding.origin.source);
        if image.len() > budget.image_bytes
            || [binding.hold, binding.stop, binding.movement, binding.patrol]
                .iter()
                .map(|w| u64::from(w.len))
                .sum::<u64>()
                > budget.profile_bytes as u64
        {
            return Err(fail("input budget"));
        }
        if [
            &binding.origin.source,
            &binding.origin.edition,
            &binding.origin.version,
        ]
        .iter()
        .any(|s| s.trim().is_empty())
            || sha256(image) != binding.image_sha256
            || registry.binding().image_sha256 != binding.image_sha256
        {
            return Err(fail("client identity mismatch"));
        }
        let pe = Pe::parse(image, budget).map_err(|e| fail(&e.to_string()))?;
        let compare = |window: &SourceWindow, prefix: &[u8]| -> Result<i32, String> {
            let b = pe.window(window, true).map_err(|e| fail(&e.to_string()))?;
            if b.len() != prefix.len() + 4 || !b.starts_with(prefix) {
                return Err(fail("unsupported order comparison"));
            }
            let id = i32::from_le_bytes(b[prefix.len()..].try_into().unwrap());
            if registry.name(id).is_none() {
                return Err(fail("order missing from selected registry"));
            }
            Ok(id)
        };
        let hold = compare(&binding.hold, &[0x3d])?;
        let stop = compare(&binding.stop, &[0x81, 0xfb])?;
        let movement = compare(&binding.movement, &[0x3d])?;
        let patrol = compare(&binding.patrol, &[0x3d])?;
        if hold == stop
            || stop == movement
            || hold == movement
            || [hold, stop, movement].contains(&patrol)
        {
            return Err(fail("ambiguous activity identifiers"));
        }
        Ok(Self {
            binding,
            hold,
            stop,
            movement,
            patrol,
            patrol_leg: None,
            ai_move: None,
            follow: None,
            move_speed: None,
            agi_move_bonus: None,
            heading: None,
        })
    }

    pub fn with_heading(
        mut self,
        image: &[u8],
        numeric: &crate::script_numeric::NumericPolicy,
        budget: RuleInputBudget,
    ) -> Result<Self, String> {
        if image.len() > budget.image_bytes
            || sha256(image) != self.binding.image_sha256
            || numeric.image_sha256() != &self.binding.image_sha256
        {
            return Err("unit heading client identity or input budget".into());
        }
        let pe = Pe::parse(image, budget).map_err(|e| e.to_string())?;
        let mut remaining = budget.profile_bytes;
        let mut read = |va, n, code| {
            remaining = remaining
                .checked_sub(n)
                .ok_or("unit heading source read budget")?;
            pe.read_from(va, code)
                .map_err(|e| e.to_string())?
                .get(..n)
                .map(<[u8]>::to_vec)
                .ok_or_else(|| "unit heading truncated source window".into())
        };
        let mut heading = heading::Rules::read(&mut read, numeric)?;
        heading.visual = Some(heading::visual::Rules::read(&mut read, numeric)?);
        heading.profile = Some(heading::profile::Rules::read(&mut read, numeric)?);
        heading.timed = Some(heading::timed::Rules::read(&mut read, numeric)?);
        self.heading = Some(heading);
        Ok(self)
    }

    pub fn heading_rules(&self) -> Option<&heading::Rules> {
        self.heading.as_ref()
    }

    /// Derive the internal `CAbilityMove` patrol-leg sub-order (`0xd0017` on 1.29.2.9231) pushed
    /// by the three patrol-leg builders (`0xb68f9a`, `0xb69239`, `0xb6a567`) into `0x698ec0`.
    pub fn with_patrol_leg(
        mut self,
        image: &[u8],
        budget: RuleInputBudget,
    ) -> Result<Self, String> {
        if image.len() > budget.image_bytes || sha256(image) != self.binding.image_sha256 {
            return Err("patrol leg client identity or input budget".into());
        }
        if sha256(image) != crate::menu_lighting::REVIEWED_IMAGE {
            return Err("patrol leg selected client differs".into());
        }
        let pe = Pe::parse(image, budget).map_err(|e| e.to_string())?;
        let mut remaining = budget.profile_bytes;
        let mut read = |va: u32, n: usize| -> Result<Vec<u8>, String> {
            remaining = remaining
                .checked_sub(n)
                .ok_or("patrol leg source read budget")?;
            pe.read_from(va, true)
                .map_err(|e| e.to_string())?
                .get(..n)
                .map(<[u8]>::to_vec)
                .ok_or_else(|| "patrol leg truncated source window".into())
        };
        const SITES: [(u32, &[u8]); 3] = [
            (0x00b6_8f93, &[0xff, 0x90, 0xec, 0x00, 0x00, 0x00, 0x50]),
            (0x00b6_9233, &[0x6a, 0x00, 0xff, 0x50, 0x64, 0x50]),
            (0x00b6_a560, &[0xff, 0x90, 0xec, 0x00, 0x00, 0x00, 0x50]),
        ];
        let b0 = read(SITES[0].0, SITES[0].1.len() + 10)?;
        let b1 = read(SITES[1].0, SITES[1].1.len() + 10)?;
        let b2 = read(SITES[2].0, SITES[2].1.len() + 10)?;
        self.patrol_leg = Some(decode_patrol_leg(
            self.patrol,
            self.movement,
            [
                (SITES[0].0, SITES[0].1, &b0),
                (SITES[1].0, SITES[1].1, &b1),
                (SITES[2].0, SITES[2].1, &b2),
            ],
        )?);
        Ok(self)
    }

    /// The derived internal patrol-leg sub-order, when admitted from the selected client image.
    pub fn patrol_leg(&self) -> Option<i32> {
        self.patrol_leg
    }

    /// Reads the `AImove` order ID (`0xd0014`) and the `0xd01aa` captain watch radius (`400.0f`)
    /// from the reviewed client image (`0xb115ac`, `0xad589f`, `0xacc088`, `0x416260`).
    pub fn with_ai_move(mut self, image: &[u8], budget: RuleInputBudget) -> Result<Self, String> {
        if image.len() > budget.image_bytes || sha256(image) != self.binding.image_sha256 {
            return Err("ai move client identity or input budget".into());
        }
        if sha256(image) != crate::menu_lighting::REVIEWED_IMAGE {
            return Err("ai move selected client differs".into());
        }
        let pe = Pe::parse(image, budget).map_err(|e| e.to_string())?;
        let mut remaining = budget.profile_bytes;
        let mut read = |va: u32, n: usize, code: bool| -> Result<Vec<u8>, String> {
            remaining = remaining
                .checked_sub(n)
                .ok_or("ai move source read budget")?;
            pe.read_from(va, code)
                .map_err(|e| e.to_string())?
                .get(..n)
                .map(<[u8]>::to_vec)
                .ok_or_else(|| "ai move truncated source window".into())
        };
        let reg = read(0x00b1_15ac, 10, true)?;
        let ctor = read(0x00ad_589f, 10, true)?;
        let push = read(0x00ac_c088, 5, true)?;
        let radius = read(0x0041_6260, 10, true)?;
        let name_va = u32::from_le_bytes(reg[1..5].try_into().expect("4-byte string va"));
        let name = read(name_va, 7, false)?;
        self.ai_move = Some(decode_ai_move(
            self.patrol,
            self.movement,
            &reg,
            &name,
            &ctor,
            &push,
            &radius,
        )?);
        Ok(self)
    }

    pub fn ai_move(&self) -> Option<(i32, f32)> {
        self.ai_move
    }

    pub fn with_follow_profiles(
        mut self,
        profiles: &[(&str, &[u8])],
        max_bytes: usize,
    ) -> Result<Self, String> {
        let ([range, structure_range], _) = pcx_objects::editor::misc::misc_scalars(
            profiles,
            ["FollowRange", "StructureFollowRange"],
            max_bytes,
        )?;
        let required = |value: Option<f32>, key: &str| {
            value
                .filter(|v| *v >= 0.0)
                .ok_or_else(|| format!("missing or negative Misc/{key}"))
        };
        self.follow = Some(FollowRules {
            range: required(range, "FollowRange")?,
            structure_range: required(structure_range, "StructureFollowRange")?,
            sources: profiles
                .iter()
                .map(|(label, bytes)| ((*label).into(), sha256(bytes)))
                .collect(),
        });
        Ok(self)
    }

    pub fn follow_rules(&self) -> Option<&FollowRules> {
        self.follow.as_ref()
    }
    pub fn with_move_speed_profiles(
        mut self,
        profiles: &[(&str, &[u8])],
        max_bytes: usize,
    ) -> Result<Self, String> {
        self.move_speed = Some(pcx_objects::editor::misc::MoveSpeedLimits::read(
            profiles, max_bytes,
        )?);
        let ([bonus], _) =
            pcx_objects::editor::misc::misc_scalars(profiles, ["AgiMoveBonus"], max_bytes)?;
        let bonus = bonus.unwrap_or(0.0);
        if !bonus.is_finite() {
            return Err("Misc/AgiMoveBonus is not finite".into());
        }
        self.agi_move_bonus = Some(bonus);
        Ok(self)
    }
    /// `Misc/AgiMoveBonus`, once the move speed profiles were read.
    pub fn agi_move_bonus(&self) -> Option<f32> {
        self.agi_move_bonus
    }
    pub fn move_speed_limits(&self) -> Option<pcx_objects::editor::misc::MoveSpeedLimits> {
        self.move_speed
    }
    pub fn binding(&self) -> &Binding {
        &self.binding
    }
}

fn decode_patrol_leg(
    patrol: i32,
    movement: i32,
    sites: [(u32, &[u8], &[u8]); 3],
) -> Result<i32, String> {
    let mut order_id = None;
    let mut callee = None;
    for (va, prefix, bytes) in sites {
        let len = prefix.len() + 10;
        if bytes.len() != len || !bytes.starts_with(prefix) || bytes[prefix.len()] != 0x68 {
            return Err(format!("patrol leg instruction differs at {va:#x}"));
        }
        let id = i32::from_le_bytes(
            bytes[prefix.len() + 1..prefix.len() + 5]
                .try_into()
                .expect("4-byte push immediate"),
        );
        if bytes[prefix.len() + 5] != 0xe8 {
            return Err(format!("patrol leg call missing at {va:#x}"));
        }
        let rel = i32::from_le_bytes(
            bytes[prefix.len() + 6..len]
                .try_into()
                .expect("4-byte call displacement"),
        );
        let next = va
            .checked_add(len as u32)
            .ok_or("patrol leg address overflow")?;
        let target = next
            .checked_add_signed(rel)
            .ok_or("patrol leg call target overflow")?;
        if id == 0 || id == patrol || id == movement {
            return Err("patrol leg order conflicts with patrol or movement".into());
        }
        match (order_id, callee) {
            (None, None) => {
                order_id = Some(id);
                callee = Some(target);
            }
            (Some(prev_id), Some(prev_target)) if prev_id == id && prev_target == target => {}
            _ => return Err("patrol leg builders disagree on order id or target".into()),
        }
    }
    order_id.ok_or_else(|| "patrol leg order missing".into())
}

#[allow(clippy::too_many_arguments)]
fn decode_ai_move(
    patrol: i32,
    movement: i32,
    reg: &[u8],
    name: &[u8],
    ctor: &[u8],
    push: &[u8],
    radius: &[u8],
) -> Result<(i32, f32), String> {
    if reg.len() != 10 || reg[0] != 0x68 || reg[5] != 0x68 {
        return Err("ai move registration instruction differs".into());
    }
    if name != b"AImove\0" {
        return Err("ai move registration name differs".into());
    }
    if ctor.len() != 10 || !ctor.starts_with(&[0xc7, 0x83, 0x78, 0x01, 0x00, 0x00]) {
        return Err("ai move captain init instruction differs".into());
    }
    if push.len() != 5 || push[0] != 0x68 {
        return Err("ai move push instruction differs".into());
    }
    if radius.len() != 10 || radius[0] != 0x68 || radius[5] != 0x68 {
        return Err("ai move watch radius instruction differs".into());
    }
    let reg_id = i32::from_le_bytes(reg[6..10].try_into().expect("4-byte order id"));
    let ctor_id = i32::from_le_bytes(ctor[6..10].try_into().expect("4-byte order id"));
    let push_id = i32::from_le_bytes(push[1..5].try_into().expect("4-byte order id"));
    if reg_id == 0 || reg_id == patrol || reg_id == movement {
        return Err("ai move order conflicts with patrol or movement".into());
    }
    if reg_id != ctor_id || reg_id != push_id {
        return Err("ai move order builders disagree".into());
    }
    let raw_radius = u32::from_le_bytes(radius[1..5].try_into().expect("4-byte radius"));
    let global_va = u32::from_le_bytes(radius[6..10].try_into().expect("4-byte global va"));
    if global_va != 0x011b_4b8c || raw_radius == 0 || raw_radius > 0x00ff_ffff {
        return Err("ai move watch radius operand differs".into());
    }
    Ok((reg_id, raw_radius as f32))
}

#[cfg(test)]
mod ai_move_tests {
    use super::decode_ai_move;

    #[test]
    fn ai_move_decoder_accepts_consistent_operands_and_refuses_mismatch() {
        let mut reg = vec![0x68];
        reg.extend(0x00eb_2b9cu32.to_le_bytes());
        reg.push(0x68);
        reg.extend(0x000d_0014i32.to_le_bytes());
        let mut ctor = vec![0xc7, 0x83, 0x78, 0x01, 0x00, 0x00];
        ctor.extend(0x000d_0014i32.to_le_bytes());
        let mut push = vec![0x68];
        push.extend(0x000d_0014i32.to_le_bytes());
        let mut radius = vec![0x68];
        radius.extend(400u32.to_le_bytes());
        radius.push(0x68);
        radius.extend(0x011b_4b8cu32.to_le_bytes());
        assert_eq!(
            decode_ai_move(
                0x000d_0016,
                0x000d_0012,
                &reg,
                b"AImove\0",
                &ctor,
                &push,
                &radius
            )
            .unwrap(),
            (0x000d_0014, 400.0)
        );
        let mut bad_push = vec![0x68];
        bad_push.extend(0x000d_0015i32.to_le_bytes());
        assert!(
            decode_ai_move(
                0x000d_0016,
                0x000d_0012,
                &reg,
                b"AImove\0",
                &ctor,
                &bad_push,
                &radius
            )
            .is_err()
        );
        assert!(
            decode_ai_move(
                0x000d_0016,
                0x000d_0012,
                &reg,
                b"move\0\0\0",
                &ctor,
                &push,
                &radius
            )
            .is_err()
        );
    }
}

#[cfg(test)]
mod patrol_leg_tests {
    use super::decode_patrol_leg;

    fn encode(va: u32, prefix: &[u8], id: i32, target: u32) -> Vec<u8> {
        let mut out = prefix.to_vec();
        out.push(0x68);
        out.extend(id.to_le_bytes());
        out.push(0xe8);
        let next = va + (prefix.len() + 10) as u32;
        out.extend((target.wrapping_sub(next) as i32).to_le_bytes());
        out
    }

    #[test]
    fn patrol_leg_decoder_accepts_consistent_relocated_builders_and_refuses_mismatch() {
        let p0 = [0xff, 0x90, 0xec, 0x00, 0x00, 0x00, 0x50];
        let p1 = [0x6a, 0x00, 0xff, 0x50, 0x64, 0x50];
        let target = 0x0050_1000;
        let id = 0x000d_1234;
        let b0 = encode(0x0060_0000, &p0, id, target);
        let b1 = encode(0x0060_0200, &p1, id, target);
        let b2 = encode(0x0060_0400, &p0, id, target);
        let got = decode_patrol_leg(
            0x000d_0016,
            0x000d_0012,
            [
                (0x0060_0000, &p0, &b0),
                (0x0060_0200, &p1, &b1),
                (0x0060_0400, &p0, &b2),
            ],
        )
        .unwrap();
        assert_eq!(got, id);

        let bad_id = encode(0x0060_0400, &p0, id + 1, target);
        assert!(
            decode_patrol_leg(
                0x000d_0016,
                0x000d_0012,
                [
                    (0x0060_0000, &p0, &b0),
                    (0x0060_0200, &p1, &b1),
                    (0x0060_0400, &p0, &bad_id),
                ],
            )
            .is_err()
        );
        let bad_target = encode(0x0060_0400, &p0, id, target + 4);
        assert!(
            decode_patrol_leg(
                0x000d_0016,
                0x000d_0012,
                [
                    (0x0060_0000, &p0, &b0),
                    (0x0060_0200, &p1, &b1),
                    (0x0060_0400, &p0, &bad_target),
                ],
            )
            .is_err()
        );
        assert!(
            decode_patrol_leg(
                id,
                0x000d_0012,
                [
                    (0x0060_0000, &p0, &b0),
                    (0x0060_0200, &p1, &b1),
                    (0x0060_0400, &p0, &b2),
                ],
            )
            .is_err()
        );
    }
}

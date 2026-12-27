//! Source-derived corpse eligibility and logical decay deadlines.
use crate::{neutral_player::sha256, pe_image::PeSections};

#[derive(Clone, Debug)]
pub struct Rules {
    pub image_sha256: [u8; 32],
    pub sources: Vec<String>,
    pub(crate) raise_mask: u32,
    pub(crate) decay_mask: u32,
    pub(crate) hero_range: [u8; 2],
    pub(crate) flesh: f64,
    pub(crate) bone: f64,
    pub(crate) structure: f64,
    pub(crate) dissipate: f64,
    /// Deferred life-regen cancellation delay (`0x8b8860` -> `0x10db050`, `0.0001f`).
    pub(crate) regen_cancel_delay: f32,
}
impl Rules {
    pub fn read(
        image: &[u8],
        profiles: &[(&str, &[u8])],
        classifier: &crate::campaign_targeting_policy::TargetingPolicy,
        max_bytes: usize,
    ) -> Result<Self, String> {
        let image_sha256 = sha256(image);
        if image.len() > 32 << 20
            || image_sha256 != crate::menu_lighting::REVIEWED_IMAGE
            || classifier.image_sha256 != image_sha256
        {
            return Err("unit decay client/classifier identity".into());
        }
        let pe = PeSections::parse(image)?;
        let bytes = pe
            .va_bytes(0x66f1bc, 62)
            .ok_or("unit death-type constructor")?;
        let [raise_mask, decay_mask] = Self::masks(bytes)?;
        let regen_cancel_delay = Self::regen_cancel_delay(image, &pe)?;
        let ([flesh, bone, structure, dissipate], sources) = Self::durations(profiles, max_bytes)?;
        Ok(Self {
            image_sha256,
            sources,
            raise_mask,
            decay_mask,
            hero_range: [classifier.hero_first, classifier.hero_last],
            flesh,
            bone,
            structure,
            dissipate,
            regen_cancel_delay,
        })
    }
    /// Gameplay phase durations in logical seconds, in MiscData order
    /// `[flesh, bone, structure, dissipate]`, with per-profile provenance in
    /// `sources`. Used by the corpse-timing comparison harness; the values
    /// remain source-derived, never copied constants.
    pub fn phase_durations(&self) -> [f64; 4] {
        [self.flesh, self.bone, self.structure, self.dissipate]
    }
    pub fn duration_sources(&self) -> &[String] {
        &self.sources
    }
    fn durations(
        profiles: &[(&str, &[u8])],
        max_bytes: usize,
    ) -> Result<([f64; 4], Vec<String>), String> {
        let ([flesh, bone, structure, dissipate], sources) =
            pcx_objects::editor::misc::misc_scalars(
                profiles,
                [
                    "DecayTime",
                    "BoneDecayTime",
                    "StructureDecayTime",
                    "DissipateTime",
                ],
                max_bytes,
            )?;
        let duration = |value: Option<f32>| {
            value
                .filter(|v| *v >= 0.)
                .map(f64::from)
                .ok_or("missing or negative unit decay duration")
        };
        Ok((
            [
                duration(flesh)?,
                duration(bone)?,
                duration(structure)?,
                duration(dissipate)?,
            ],
            sources,
        ))
    }
    fn masks(bytes: &[u8]) -> Result<[u32; 2], String> {
        let b = bytes.get(..62).ok_or("truncated death-type constructor")?;
        // Both TESTs read the same descriptor's deathType; the branches write unit raise/decay flags.
        if b[..6] != [0xf6, 0x86, 0x9c, 1, 0, 0]
            || b[7..20]
                != [
                    0x74, 12, 0x81, 0xa3, 0x64, 1, 0, 0, 0xff, 0xef, 0xff, 0xff, 0xeb,
                ]
            || b[20..31] != [10, 0x81, 0x8b, 0x64, 1, 0, 0, 0, 0x10, 0, 0]
            || b[31..37] != b[..6]
            || b[38..]
                != [
                    0x74, 12, 0x81, 0x8b, 0x64, 1, 0, 0, 0, 2, 0, 0, 0xeb, 10, 0x81, 0xa3, 0x64, 1,
                    0, 0, 0xff, 0xfd, 0xff, 0xff,
                ]
        {
            return Err("unit death-type branch relationship".into());
        }
        let masks = [u32::from(b[6]), u32::from(b[37])];
        if masks.iter().any(|v| !v.is_power_of_two()) || masks[0] & masks[1] != 0 {
            return Err("unit death-type masks".into());
        }
        Ok(masks)
    }
    /// Decodes the deferred stat-cancel minimum delay from `0x8b8883..0x8b88a4`
    /// (`0x8b8860`, called via `0x6a0090 -> 0x6830d0 (0x683276) -> 0x6a0f20 -> 0x801c90`).
    fn regen_cancel_delay(image: &[u8], pe: &PeSections<'_>) -> Result<f32, String> {
        let b = pe
            .va_bytes(0x8b8883, 33)
            .ok_or("stat-cancel delay window")?;
        Self::regen_cancel_delay_from_window(b, |va| {
            if let Some(bytes) = pe.va_bytes(va, 4) {
                Ok(f32::from_le_bytes(bytes.try_into().expect("4 bytes")))
            } else if Self::va_in_data_bss(image, pe.image_base, va, 4) {
                // Uninitialized `.data` tail (e.g. `0x112d88c` on 1.29.2.9231) is zero-filled by the loader.
                Ok(0.0)
            } else {
                Err("stat-cancel float operand".into())
            }
        })
    }
    /// Returns true when `[va, va + len)` lies inside `.data`'s zero-filled virtual tail
    /// (`raw_size..virtual_size`).
    fn va_in_data_bss(image: &[u8], image_base: u32, va: u32, len: u32) -> bool {
        let Some(pe_at) = image
            .get(0x3c..0x40)
            .and_then(|b| b.try_into().ok())
            .map(u32::from_le_bytes)
            .map(|x| x as usize)
        else {
            return false;
        };
        let Some(coff) = image.get(pe_at + 4..pe_at + 24) else {
            return false;
        };
        let num_sections = u16::from_le_bytes([coff[2], coff[3]]) as usize;
        let opt_size = u16::from_le_bytes([coff[16], coff[17]]) as usize;
        let table_at = pe_at + 24 + opt_size;
        let Some(end) = va.checked_add(len) else {
            return false;
        };
        (0..num_sections).any(|i| {
            let Some(hdr) = image.get(table_at + i * 40..table_at + (i + 1) * 40) else {
                return false;
            };
            if &hdr[..8] != b".data\0\0\0" {
                return false;
            }
            let vsize = u32::from_le_bytes(hdr[8..12].try_into().expect("4 bytes"));
            let rva = u32::from_le_bytes(hdr[12..16].try_into().expect("4 bytes"));
            let rsize = u32::from_le_bytes(hdr[16..20].try_into().expect("4 bytes"));
            let Some(raw_end) = image_base
                .checked_add(rva)
                .and_then(|b| b.checked_add(rsize))
            else {
                return false;
            };
            let Some(virt_end) = image_base
                .checked_add(rva)
                .and_then(|b| b.checked_add(vsize))
            else {
                return false;
            };
            va >= raw_end && end <= virt_end
        })
    }
    fn regen_cancel_delay_from_window(
        b: &[u8],
        read_f32: impl Fn(u32) -> Result<f32, String>,
    ) -> Result<f32, String> {
        let b = b.get(..33).ok_or("truncated stat-cancel delay window")?;
        if b[..2] != [0x8b, 0x0d]
            || b[6..12] != [0x8b, 0xf0, 0xf3, 0x0f, 0x10, 0x05]
            || b[16..29]
                != [
                    0x8d, 0x45, 0xfc, 0x89, 0x4d, 0xfc, 0x0f, 0x2f, 0x45, 0xfc, 0x0f, 0x47, 0x0d,
                ]
        {
            return Err("stat-cancel delay instruction shape".into());
        }
        let zero_va = u32::from_le_bytes(b[2..6].try_into().expect("4 bytes"));
        let eps_va = u32::from_le_bytes(b[12..16].try_into().expect("4 bytes"));
        let eps_va2 = u32::from_le_bytes(b[29..33].try_into().expect("4 bytes"));
        if eps_va != eps_va2 {
            return Err("stat-cancel delay operand mismatch".into());
        }
        let zero = read_f32(zero_va)?;
        if zero != 0.0 {
            return Err("stat-cancel base delay is not zero".into());
        }
        let delay = read_f32(eps_va)?;
        if !delay.is_finite() || delay <= 0.0 {
            return Err("stat-cancel minimum delay must be finite and positive".into());
        }
        Ok(delay)
    }
    #[cfg(any(test, feature = "test-fixtures"))]
    pub fn fixture() -> Self {
        Self {
            image_sha256: [0x42; 32],
            sources: vec!["synthetic decay rules".into()],
            raise_mask: 4,
            decay_mask: 8,
            hero_range: *b"HK",
            flesh: 0.75,
            bone: 1.25,
            structure: 2.5,
            dissipate: 0.625,
            regen_cancel_delay: 0.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Alive,
    Dying,
    Flesh,
    Bone,
    Dissipating,
    Remains,
    Hidden,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Unit,
    Structure,
    Hero,
}
#[derive(Clone, Debug, PartialEq)]
pub struct State {
    pub(crate) kind: Kind,
    pub(crate) death: f64,
    pub(crate) raises: bool,
    pub(crate) decays: bool,
    pub(crate) phase: Phase,
    pub(crate) deadline: Option<f64>,
    pub(crate) remaining: f64,
    pub(crate) suspended: bool,
}
impl State {
    pub fn phase(&self) -> Phase {
        self.phase
    }
    pub fn suspended(&self) -> bool {
        self.suspended
    }
    pub fn deadline(&self) -> Option<f64> {
        self.deadline
    }
    pub fn remaining(&self) -> f64 {
        self.remaining
    }
    pub fn kind(&self) -> Kind {
        self.kind
    }
    pub fn death_duration(&self) -> f64 {
        self.death
    }
    /// Native-qualified suspension phases: dead Flesh/Bone only.
    /// Selected-image handler `4af8e0` qualifies those states before action
    /// retirement; Dying/Dissipating/Remains/Hidden never acquire a decay timer
    /// suspension here. This predicate is source-derived; the resume-remaining
    /// policy below remains a labeled recreation choice.
    pub(crate) fn suspend_eligible(&self) -> bool {
        matches!(self.phase, Phase::Flesh | Phase::Bone)
    }
    /// Save the current phase's remaining lifetime and clear its deadline.
    /// Leaves animation playback untouched: script-driven freezing stays with
    /// `SetUnitTimeScale`, not with decay suspension.
    pub(crate) fn suspend_at(&mut self, now: f64) {
        self.remaining = self.deadline.map_or(0., |at| (at - now).max(0.));
        self.deadline = None;
        self.suspended = true;
    }
    /// Restore the saved remaining lifetime at the current clock.
    pub(crate) fn resume_at(&mut self, now: f64) -> Result<(), String> {
        self.suspended = false;
        self.schedule(now, self.remaining)
    }
    pub(crate) fn begin(&mut self, now: f64) -> Result<(), String> {
        self.phase = Phase::Dying;
        self.suspended = false;
        self.schedule(now, self.death)
    }
    pub(crate) fn schedule(&mut self, now: f64, duration: f64) -> Result<(), String> {
        let deadline = now + duration;
        if !now.is_finite() || !deadline.is_finite() || now < 0. || duration < 0. {
            return Err("unit decay clock overflow".into());
        }
        self.remaining = duration;
        self.deadline = Some(deadline);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn masks_are_operand_driven_and_truncated_or_mutated_branches_refuse() {
        let mut bytes = vec![
            0xf6, 0x86, 0x9c, 1, 0, 0, 4, 0x74, 12, 0x81, 0xa3, 0x64, 1, 0, 0, 0xff, 0xef, 0xff,
            0xff, 0xeb, 10, 0x81, 0x8b, 0x64, 1, 0, 0, 0, 0x10, 0, 0, 0xf6, 0x86, 0x9c, 1, 0, 0, 8,
            0x74, 12, 0x81, 0x8b, 0x64, 1, 0, 0, 0, 2, 0, 0, 0xeb, 10, 0x81, 0xa3, 0x64, 1, 0, 0,
            0xff, 0xfd, 0xff, 0xff,
        ];
        assert_eq!(Rules::masks(&bytes).unwrap(), [4, 8]);
        for i in 0..bytes.len() {
            assert!(Rules::masks(&bytes[..i]).is_err());
        }
        for i in [0, 7, 8, 31, 38, 39, 51] {
            let mut b = bytes.clone();
            b[i] ^= 1;
            assert!(Rules::masks(&b).is_err());
        }
        bytes[37] = 4;
        assert!(Rules::masks(&bytes).is_err());
    }
    #[test]
    fn nonstock_profiles_override_independently_and_bad_or_missing_values_refuse() {
        let base=b"[Misc]\nDecayTime=0.625\nBoneDecayTime=3.75\nStructureDecayTime=4.125\nDissipateTime=0.875\n";
        let edit = b"[Misc]\nBoneDecayTime=7.5\n";
        let (values, sources) = Rules::durations(&[("stock", base), ("map", edit)], 4096).unwrap();
        assert_eq!(values, [0.625, 7.5, 4.125, 0.875]);
        assert_eq!(sources, ["stock", "map"]);
        assert!(Rules::durations(&[("stock", base)], 4).is_err());
        for bad in [
            "",
            "[Misc]\nDecayTime=NaN",
            "[Misc]\nDecayTime=-1",
            "[Misc]\nDecayTime=1\nDecayTime=2",
        ] {
            let profiles = if bad.is_empty() {
                vec![("missing", bad.as_bytes())]
            } else {
                vec![("stock", base.as_slice()), ("map", bad.as_bytes())]
            };
            assert!(Rules::durations(&profiles, 4096).is_err());
        }
    }
    #[test]
    #[ignore = "requires locally supplied PCX_WAR3_EXE and PCX_UNIT_MISC"]
    fn reviewed_source_decodes() {
        let image = std::fs::read(std::env::var("PCX_WAR3_EXE").unwrap()).unwrap();
        let misc = std::fs::read(std::env::var("PCX_UNIT_MISC").unwrap()).unwrap();
        let classifier = crate::campaign_targeting_policy::TargetingPolicy::read(
            &image,
            crate::neutral_player::RuleInputBudget {
                image_bytes: 32 << 20,
                profile_bytes: 8 << 20,
                sections: 96,
            },
        )
        .unwrap();
        let rules = Rules::read(
            &image,
            &[("selected Units/MiscData.txt", &misc)],
            &classifier,
            8 << 20,
        )
        .unwrap();
        assert_eq!([rules.raise_mask, rules.decay_mask], [1, 2]);
        assert_eq!(rules.regen_cancel_delay.to_bits(), 0x38d1_b717);
        assert!(rules.flesh > 0. && rules.bone > rules.flesh);
    }
    #[test]
    fn regen_cancel_delay_window_decodes_operand_and_refuses_mutations() {
        let mut window = [
            0x8b, 0x0d, 0x10, 0x00, 0x00, 0x00, 0x8b, 0xf0, 0xf3, 0x0f, 0x10, 0x05, 0x20, 0x00,
            0x00, 0x00, 0x8d, 0x45, 0xfc, 0x89, 0x4d, 0xfc, 0x0f, 0x2f, 0x45, 0xfc, 0x0f, 0x47,
            0x0d, 0x20, 0x00, 0x00, 0x00,
        ];
        let delay = Rules::regen_cancel_delay_from_window(&window, |va| match va {
            0x10 => Ok(0.0),
            0x20 => Ok(f32::from_bits(0x38d1_b717)),
            _ => Err("bad va".into()),
        })
        .unwrap();
        assert_eq!(delay.to_bits(), 0x38d1_b717);
        assert!(Rules::regen_cancel_delay_from_window(&window[..32], |_| Ok(0.0)).is_err());
        assert!(
            Rules::regen_cancel_delay_from_window(&window, |va| match va {
                0x10 => Ok(1.0),
                _ => Ok(0.0001),
            })
            .is_err()
        );
        assert!(Rules::regen_cancel_delay_from_window(&window, |_| Ok(0.0)).is_err());
        window[29] ^= 1;
        assert!(Rules::regen_cancel_delay_from_window(&window, |_| Ok(0.0)).is_err());

        // Minimal PE32 with one `.data` section: rva=0x2000, rsize=0x100, vsize=0x200.
        let mut pe = vec![0u8; 0x200];
        pe[0x3c..0x40].copy_from_slice(&0x40u32.to_le_bytes());
        pe[0x46..0x48].copy_from_slice(&1u16.to_le_bytes()); // NumberOfSections
        pe[0x54..0x56].copy_from_slice(&0x60u16.to_le_bytes()); // SizeOfOptionalHeader
        let sec = 0x40 + 24 + 0x60;
        pe[sec..sec + 8].copy_from_slice(b".data\0\0\0");
        pe[sec + 8..sec + 12].copy_from_slice(&0x200u32.to_le_bytes()); // VirtualSize
        pe[sec + 12..sec + 16].copy_from_slice(&0x2000u32.to_le_bytes()); // VirtualAddress
        pe[sec + 16..sec + 20].copy_from_slice(&0x100u32.to_le_bytes()); // SizeOfRawData
        let base = 0x40_0000u32;
        assert!(Rules::va_in_data_bss(&pe, base, base + 0x2100, 4));
        assert!(Rules::va_in_data_bss(&pe, base, base + 0x21fc, 4));
        assert!(!Rules::va_in_data_bss(&pe, base, base + 0x20fc, 4));
        assert!(!Rules::va_in_data_bss(&pe, base, base + 0x21fd, 4));
        pe[sec..sec + 8].copy_from_slice(b".text\0\0\0");
        assert!(!Rules::va_in_data_bss(&pe, base, base + 0x2100, 4));
    }
}

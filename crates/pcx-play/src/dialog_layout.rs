//! Reviewed client ScriptDialog dynamic geometry; every numeric operand is read.
use crate::{
    neutral_player::{RuleInputBudget, Sha256Digest, sha256},
    neutral_rule_input::Pe,
    scripts::AssetIdentity,
};
#[derive(Clone, Debug)]
pub struct Rules {
    pub origin: AssetIdentity,
    pub image_sha256: Sha256Digest,
    caption_extra: f32,
    height_gap: f32,
    padding: f32,
    minimum_height: f32,
    round_step: f32,
    round_period: f64,
    half: f32,
    minimum_caption_top: f32,
    caption_button_gap: f32,
    empty_button_top: f32,
    button_gap: f32,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Geometry {
    pub height: f32,
    pub caption_top: f32,
    pub first_button_top: f32,
    pub button_step: f32,
}
impl Rules {
    pub fn reviewed_legacy(image: &[u8], origin: AssetIdentity) -> Result<Self, String> {
        let fail = |why: &str| format!("script dialog layout {}: {why}", origin.source);
        if image.len() > 32 << 20
            || sha256(image) != crate::menu_lighting::REVIEWED_IMAGE
            || [&origin.source, &origin.edition, &origin.version]
                .iter()
                .any(|s| s.trim().is_empty())
        {
            return Err(fail("unsupported client identity"));
        }
        let pe = Pe::parse(
            image,
            RuleInputBudget {
                image_bytes: 32 << 20,
                profile_bytes: 64 << 10,
                sections: 96,
            },
        )
        .map_err(|e| fail(&e.to_string()))?;
        Self::decode(origin.clone(), sha256(image), |va, len, code| {
            pe.read_from(va, code)
                .map_err(|e| e.to_string())?
                .get(..len)
                .ok_or_else(|| "truncated dialog instruction/data record".into())
                .map(<[u8]>::to_vec)
        })
        .map_err(|e| fail(&e))
    }
    fn decode(
        origin: AssetIdentity,
        image_sha256: Sha256Digest,
        mut read: impl FnMut(u32, usize, bool) -> Result<Vec<u8>, String>,
    ) -> Result<Self, String> {
        fn reference(
            read: &mut impl FnMut(u32, usize, bool) -> Result<Vec<u8>, String>,
            va: u32,
            opcode: &[u8],
            bytes: usize,
        ) -> Result<Vec<u8>, String> {
            let instruction = read(va, opcode.len() + 4, true)?;
            if instruction.get(..opcode.len()) != Some(opcode) {
                return Err(format!("unsupported dialog instruction at {va:#x}"));
            }
            let pointer = u32::from_le_bytes(
                instruction[opcode.len()..]
                    .try_into()
                    .map_err(|_| "truncated dialog operand")?,
            );
            read(pointer, bytes, false)
        }
        let mut float = |va, opcode: &[u8]| -> Result<f32, String> {
            let bytes = reference(&mut read, va, opcode, 4)?;
            Ok(f32::from_le_bytes(
                bytes
                    .as_slice()
                    .try_into()
                    .map_err(|_| "truncated dialog float")?,
            ))
        };
        let caption_extra = float(0x649bc5, &[0xf3, 0x0f, 0x58, 0x05])?;
        let height_gap = float(0x649bcd, &[0xf3, 0x0f, 0x58, 0x05])?;
        let padding = float(0x649bd5, &[0xf3, 0x0f, 0x58, 0x05])?;
        let minimum_height = float(0x649c5c, &[0xf3, 0x0f, 0x10, 0x05])?;
        let round_step = float(0x649cc3, &[0xf3, 0x0f, 0x58, 0x05])?;
        let half = float(0x649cf0, &[0xf3, 0x0f, 0x59, 0x05])?;
        let bytes = reference(&mut read, 0x649c98, &[0xdd, 0x05], 8)?;
        let round_period = f64::from_le_bytes(
            bytes
                .as_slice()
                .try_into()
                .map_err(|_| "truncated dialog rounding period")?,
        );
        let mut negative_immediate = |va| -> Result<f32, String> {
            let instruction = read(va, 8, true)?;
            if instruction.get(..4) != Some(&[0xc7, 0x44, 0x24, 0x04]) {
                return Err(format!("unsupported dialog anchor instruction at {va:#x}"));
            }
            let value = f32::from_le_bytes(
                instruction[4..]
                    .try_into()
                    .map_err(|_| "truncated dialog anchor operand")?,
            );
            if !value.is_finite() || value > 0. {
                return Err("invalid negative dialog anchor operand".into());
            }
            Ok(-value)
        };
        let minimum_caption_top = negative_immediate(0x649c78)?;
        let caption_button_gap = negative_immediate(0x629277)?;
        let empty_button_top = negative_immediate(0x62929a)?;
        let button_gap = negative_immediate(0x6292ec)?;
        if [
            caption_extra,
            height_gap,
            padding,
            minimum_height,
            round_step,
            half,
            minimum_caption_top,
            caption_button_gap,
            empty_button_top,
            button_gap,
        ]
        .iter()
        .any(|v| !v.is_finite() || *v < 0.)
            || minimum_height <= 0.
            || round_step <= 0.
            || half <= 0.
            || !round_period.is_finite()
            || round_period <= 0.
        {
            return Err("invalid dialog geometry operand".into());
        }
        Ok(Self {
            origin,
            image_sha256,
            caption_extra,
            height_gap,
            padding,
            minimum_height,
            round_step,
            round_period,
            half,
            minimum_caption_top,
            caption_button_gap,
            empty_button_top,
            button_gap,
        })
    }
    /// Height/rounding and title/button anchors follow reviewed client arithmetic.
    /// Caption and button extents are supplied by their source-backed text/control layout.
    pub fn geometry(
        &self,
        caption_height: Option<f32>,
        button_height: f32,
        count: usize,
    ) -> Result<Geometry, String> {
        if !button_height.is_finite()
            || button_height <= 0.
            || caption_height.is_some_and(|h| !h.is_finite() || h < 0.)
        {
            return Err("invalid script dialog content extent".into());
        }
        let count = u32::try_from(count)
            .map_err(|_| "script dialog button count exceeds native record range")?;
        let caption = caption_height.map_or(self.padding, |h| {
            ((h + self.caption_extra) + self.height_gap) + self.padding
        });
        let buttons = if count == 0 {
            self.padding
        } else {
            ((button_height + self.height_gap) * count as f32 - self.height_gap) + self.padding
        };
        let total = caption + buttons;
        if !total.is_finite() {
            return Err("script dialog content height overflow".into());
        }
        let (height, caption_top) = if self.minimum_height > total {
            (self.minimum_height, self.minimum_caption_top)
        } else {
            let remainder = (f64::from(total) % self.round_period) as f32;
            let height = if remainder != 0. {
                (total - remainder) + self.round_step
            } else {
                total
            };
            let top = (height - ((total - self.padding) - self.padding)) * self.half;
            (height, top)
        };
        let first_button_top = caption_height.map_or(self.empty_button_top, |h| {
            (caption_top + h) + self.caption_button_gap
        });
        let button_step = button_height + self.button_gap;
        if [height, caption_top, first_button_top, button_step]
            .iter()
            .any(|v| !v.is_finite() || *v < 0.)
            || height <= 0.
        {
            return Err("script dialog geometry is unrepresentable".into());
        }
        Ok(Geometry {
            height,
            caption_top,
            first_button_top,
            button_step,
        })
    }
}
/// Decodes `CWorldFrameWar3`'s pause light (`0x609692..0x6096cb`) from a
/// reviewed Legacy client image and returns the equivalent black world-dim
/// scrim alpha (`1.0 - rgb * ambient_intensity`), rejecting non-uniform RGB or
/// non-zero diffuse intensity.
pub fn pause_dim_alpha(image: &[u8], origin: AssetIdentity) -> Result<f32, String> {
    let fail = |why: &str| format!("pause world light {}: {why}", origin.source);
    if image.len() > 32 << 20
        || sha256(image) != crate::menu_lighting::REVIEWED_IMAGE
        || [&origin.source, &origin.edition, &origin.version]
            .iter()
            .any(|s| s.trim().is_empty())
    {
        return Err(fail("unsupported client identity"));
    }
    let pe = Pe::parse(
        image,
        RuleInputBudget {
            image_bytes: 32 << 20,
            profile_bytes: 64 << 10,
            sections: 96,
        },
    )
    .map_err(|e| fail(&e.to_string()))?;
    decode_pause_dim_alpha(|va, len, code| {
        pe.read_from(va, code)
            .map_err(|e| e.to_string())?
            .get(..len)
            .ok_or_else(|| "truncated pause light instruction/data record".into())
            .map(<[u8]>::to_vec)
    })
    .map_err(|e| fail(&e))
}

fn decode_pause_dim_alpha(
    mut read: impl FnMut(u32, usize, bool) -> Result<Vec<u8>, String>,
) -> Result<f32, String> {
    // 0x609692: mov [esp], <ambient:f32>; push 2
    let amb = read(0x609692, 9, true)?;
    if amb[..3] != [0xc7, 0x04, 0x24] || amb[7..9] != [0x6a, 0x02] {
        return Err("unsupported pause light ambient instruction".into());
    }
    let ambient = f32::from_le_bytes(amb[3..7].try_into().unwrap());
    // 0x6096aa: mov [esp], <diffuse:f32>; push 3
    let diff = read(0x6096aa, 9, true)?;
    if diff[..3] != [0xc7, 0x04, 0x24] || diff[7..9] != [0x6a, 0x03] {
        return Err("unsupported pause light diffuse instruction".into());
    }
    let diffuse = f32::from_le_bytes(diff[3..7].try_into().unwrap());
    if diffuse != 0. {
        return Err("non-zero pause light diffuse intensity unsupported".into());
    }
    // 0x6096be: push <color_va:u32>; push 0
    let col_ins = read(0x6096be, 7, true)?;
    if col_ins[0] != 0x68 || col_ins[5..7] != [0x6a, 0x00] {
        return Err("unsupported pause light color instruction".into());
    }
    let color_va = u32::from_le_bytes(col_ins[1..5].try_into().unwrap());
    let col_bytes = read(color_va, 12, false)?;
    let r = f32::from_le_bytes(col_bytes[0..4].try_into().unwrap());
    let g = f32::from_le_bytes(col_bytes[4..8].try_into().unwrap());
    let b = f32::from_le_bytes(col_bytes[8..12].try_into().unwrap());
    if ![ambient, r, g, b].iter().all(|v| v.is_finite())
        || !(0.0..=1.0).contains(&ambient)
        || [r, g, b].iter().any(|c| !(0.0..=1.0).contains(c))
        || r != g
        || g != b
    {
        return Err("invalid or non-uniform pause light color/intensity".into());
    }
    Ok(1.0 - r * ambient)
}

/// Decodes `CTextArea`'s unconditional right wrap margin (`0x885cda`:
/// `subss xmm1, dword ptr [0xec8f14]` = `0.0165f`) subtracted alongside
/// `scrollbar->GetWidth()` and `2 * inset` in `0x885c20` / `0x885320`.
pub fn text_area_wrap_margin(image: &[u8], origin: AssetIdentity) -> Result<f32, String> {
    let fail = |why: &str| format!("text area wrap margin {}: {why}", origin.source);
    if image.len() > 32 << 20
        || sha256(image) != crate::menu_lighting::REVIEWED_IMAGE
        || [&origin.source, &origin.edition, &origin.version]
            .iter()
            .any(|s| s.trim().is_empty())
    {
        return Err(fail("unsupported client identity"));
    }
    let pe = Pe::parse(
        image,
        RuleInputBudget {
            image_bytes: 32 << 20,
            profile_bytes: 64 << 10,
            sections: 96,
        },
    )
    .map_err(|e| fail(&e.to_string()))?;
    decode_text_area_wrap_margin(|va, len, code| {
        pe.read_from(va, code)
            .map_err(|e| e.to_string())?
            .get(..len)
            .ok_or_else(|| "truncated text area margin instruction/data record".into())
            .map(<[u8]>::to_vec)
    })
    .map_err(|e| fail(&e))
}

fn decode_text_area_wrap_margin(
    mut read: impl FnMut(u32, usize, bool) -> Result<Vec<u8>, String>,
) -> Result<f32, String> {
    // 0x885cda: subss xmm1, dword ptr [addr]
    let ins = read(0x885cda, 8, true)?;
    if ins[..4] != [0xf3, 0x0f, 0x5c, 0x0d] {
        return Err("unsupported text area wrap margin instruction".into());
    }
    let addr = u32::from_le_bytes(ins[4..8].try_into().unwrap());
    let val = f32::from_le_bytes(read(addr, 4, false)?.try_into().unwrap());
    if !val.is_finite() || !(0.0..=0.2).contains(&val) {
        return Err("invalid text area wrap margin operand".into());
    }
    Ok(val)
}

/// Native `CCampaignListBox` / `CCampaignListBoxItem` geometry and text style
/// decoded from Legacy 1.29.2.9231 (`0x557f69..0x557fc6`, `0x52b97d..0x52b996`,
/// `0x52fa9b..0x52fdba`).
#[derive(Clone, Debug, PartialEq)]
pub struct CampaignListLayout {
    pub list_width: f32,
    pub list_height: f32,
    pub list_offset: [f32; 2],
    pub row_height: f32,
    pub row_gap: f32,
    pub icon_size: [f32; 2],
    pub icon_offset_x: f32,
    pub header_offset: [f32; 2],
    pub font_key: String,
    pub header_height_key: String,
    pub name_height_key: String,
    pub header_colour: u32,
    pub name_colour: u32,
    pub shadow_colour: u32,
    pub shadow_offset: [f32; 2],
}

pub fn campaign_list_layout(
    image: &[u8],
    origin: AssetIdentity,
) -> Result<CampaignListLayout, String> {
    let fail = |why: &str| format!("campaign list layout {}: {why}", origin.source);
    if image.len() > 32 << 20
        || sha256(image) != crate::menu_lighting::REVIEWED_IMAGE
        || [&origin.source, &origin.edition, &origin.version]
            .iter()
            .any(|s| s.trim().is_empty())
    {
        return Err(fail("unsupported client identity"));
    }
    let pe = Pe::parse(
        image,
        RuleInputBudget {
            image_bytes: 32 << 20,
            profile_bytes: 64 << 10,
            sections: 96,
        },
    )
    .map_err(|e| fail(&e.to_string()))?;
    decode_campaign_list_layout(|va, len, code| {
        pe.read_from(va, code)
            .map_err(|e| e.to_string())?
            .get(..len)
            .ok_or_else(|| "truncated campaign list instruction/data record".into())
            .map(<[u8]>::to_vec)
    })
    .map_err(|e| fail(&e))
}

fn decode_campaign_list_layout(
    mut read: impl FnMut(u32, usize, bool) -> Result<Vec<u8>, String>,
) -> Result<CampaignListLayout, String> {
    let f32_at = |read: &mut dyn FnMut(u32, usize, bool) -> Result<Vec<u8>, String>,
                  va: u32,
                  prefix: &[u8]|
     -> Result<f32, String> {
        let bytes = read(va, prefix.len() + 4, true)?;
        if !bytes.starts_with(prefix) {
            return Err(format!("unsupported instruction at {va:#x}"));
        }
        let val = f32::from_le_bytes(bytes[prefix.len()..].try_into().unwrap());
        if !val.is_finite() {
            return Err(format!("non-finite operand at {va:#x}"));
        }
        Ok(val)
    };
    let cstr_at = |read: &mut dyn FnMut(u32, usize, bool) -> Result<Vec<u8>, String>,
                   va: u32|
     -> Result<String, String> {
        let ins = read(va, 5, true)?;
        if ins[0] != 0x68 {
            return Err(format!("unsupported push string instruction at {va:#x}"));
        }
        let ptr = u32::from_le_bytes(ins[1..5].try_into().unwrap());
        let raw = read(ptr, 64, false)?;
        let end = raw
            .iter()
            .position(|&b| b == 0)
            .ok_or_else(|| format!("unterminated string at {ptr:#x}"))?;
        String::from_utf8(raw[..end].to_vec())
            .map_err(|_| format!("invalid utf-8 string at {ptr:#x}"))
    };
    let argb_at = |read: &mut dyn FnMut(u32, usize, bool) -> Result<Vec<u8>, String>,
                   va: u32|
     -> Result<u32, String> {
        let ins = read(va, 5, true)?;
        if ins[0] != 0x68 {
            return Err(format!("unsupported push colour instruction at {va:#x}"));
        }
        let ptr = u32::from_le_bytes(ins[1..5].try_into().unwrap());
        Ok(u32::from_le_bytes(read(ptr, 4, false)?.try_into().unwrap()))
    };
    let list_width = f32_at(&mut read, 0x557f69, &[0xc7, 0x04, 0x24])?;
    let list_height = f32_at(&mut read, 0x557f82, &[0xc7, 0x04, 0x24])?;
    let list_offset_y = f32_at(&mut read, 0x557f9d, &[0xc7, 0x44, 0x24, 0x04])?;
    let list_offset_x = f32_at(&mut read, 0x557fa7, &[0xc7, 0x04, 0x24])?;
    let row_height = f32_at(&mut read, 0x52b97d, &[0xc7, 0x86, 0x40, 0x02, 0x00, 0x00])?;
    let row_gap = f32_at(&mut read, 0x52b98c, &[0xc7, 0x86, 0x44, 0x02, 0x00, 0x00])?;
    let icon_width = f32_at(&mut read, 0x52fa9b, &[0xc7, 0x04, 0x24])?;
    let icon_height = f32_at(&mut read, 0x52fab4, &[0xc7, 0x04, 0x24])?;
    let icon_offset_x = f32_at(&mut read, 0x52fadf, &[0xc7, 0x04, 0x24])?;
    let header_offset_y = f32_at(&mut read, 0x52fc15, &[0xc7, 0x44, 0x24, 0x04])?;
    let header_offset_x = f32_at(&mut read, 0x52fc1f, &[0xc7, 0x04, 0x24])?;
    let header_height_key = cstr_at(&mut read, 0x52fc3e)?;
    let font_key = cstr_at(&mut read, 0x52fc6c)?;
    let shadow_offset_x = f32_at(&mut read, 0x52fc88, &[0xc7, 0x45, 0xec])?;
    let shadow_offset_y = f32_at(&mut read, 0x52fc93, &[0xc7, 0x45, 0xf0])?;
    let shadow_bytes = read(0x52fc9a, 6, true)?;
    if shadow_bytes[..2] != [0xc7, 0x00] {
        return Err("unsupported campaign shadow colour instruction".into());
    }
    let shadow_colour = u32::from_le_bytes(shadow_bytes[2..6].try_into().unwrap());
    let header_colour = argb_at(&mut read, 0x52fcbe)?;
    let name_height_key = cstr_at(&mut read, 0x52fd2b)?;
    let name_colour = argb_at(&mut read, 0x52fdab)?;
    if [list_width, list_height, row_height, icon_width, icon_height]
        .iter()
        .any(|v| *v <= 0.0)
        || row_gap < 0.0
    {
        return Err("invalid campaign list extent".into());
    }
    Ok(CampaignListLayout {
        list_width,
        list_height,
        list_offset: [list_offset_x, list_offset_y],
        row_height,
        row_gap,
        icon_size: [icon_width, icon_height],
        icon_offset_x,
        header_offset: [header_offset_x, header_offset_y],
        font_key,
        header_height_key,
        name_height_key,
        header_colour,
        name_colour,
        shadow_colour,
        shadow_offset: [shadow_offset_x, shadow_offset_y],
    })
}

/// Native overhead unit health and mana bar geometry, skin keys and colour
/// operands decoded from Legacy 1.29.2.9231 (`CPreselectUI`
/// `0x5fb144..0x5fb33a`, `CStatBar` `0x621a00`, `0x621ae6..0x621b04`, skin key
/// table `0xe945e0`/`0xe945f4`, `CStatBar::vt[+0x7c]` `0x65cdd0..0x65ce4b`), and
/// their placement above a unit (`docs/re-notes/overhead-bars.md`).
#[derive(Clone, Debug, PartialEq)]
pub struct HealthBarRules {
    pub default_width: f32,
    pub height: f32,
    pub scale_mul: f32,
    pub border_inset: f32,
    pub high_threshold: f32,
    pub low_threshold: f32,
    pub mid_offset: f32,
    pub low_divisor: f32,
    pub channel_max: f32,
    pub hp_fill_key: String,
    pub mana_fill_key: String,
    pub mana_colour: [u8; 4],
    /// How far the top of the HP bar is above the top of the mana bar.
    pub hp_above_mana: f32,
    /// World units between the standing model and its bars.
    pub head_clearance: f32,
    /// Models taller than this use `unmeasured_height`.
    pub tallest: f32,
    pub unmeasured_height: f32,
    /// Terrain hides the bars when it is hit within this part of the way to the unit.
    pub sight_reach: f32,
    /// Part of the bar height at which the first sight line aims.
    pub sight_aim: f32,
}

impl HealthBarRules {
    /// Height of the bars above the unit's position (`0x67ddf0`), from the maximum
    /// extent of the sequence it stands in. The client compares Y with Z, so a
    /// building wider than it is tall lifts its bars by its width.
    pub fn unit_height(&self, maximum_extent: [f32; 3], scale: f32) -> f32 {
        let [_, y, z] = maximum_extent.map(|v| v * scale);
        let height = y.max(z);
        if (0.0..=self.tallest).contains(&height) {
            height + self.head_clearance
        } else {
            self.unmeasured_height
        }
    }

    /// Exact `CStatBar::vt[+0x7c]` (`0x65cdd0..0x65ce4b`) HP colour ramp
    /// returning `[r, g, b, a]` bytes (clamping `frac` to `0.0..=1.0`).
    pub fn hp_colour(&self, frac: f32) -> [u8; 4] {
        let f = if frac.is_finite() {
            frac.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let clamp_u8 = |v: f32| v.clamp(0.0, self.channel_max) as u8;
        if f > self.high_threshold {
            let r = self.channel_max - 2.0 * (f - self.mid_offset) * self.channel_max;
            [clamp_u8(r), clamp_u8(self.channel_max), 0, 255]
        } else if f > self.low_threshold {
            let g = (f / self.high_threshold) * self.channel_max;
            [clamp_u8(self.channel_max), clamp_u8(g), 0, 255]
        } else {
            let g = (f / self.low_divisor) * self.channel_max;
            [clamp_u8(self.channel_max), clamp_u8(g), 0, 255]
        }
    }
}

pub fn health_bar_rules(image: &[u8], origin: AssetIdentity) -> Result<HealthBarRules, String> {
    let fail = |why: &str| format!("health bar rules {}: {why}", origin.source);
    if image.len() > 32 << 20
        || sha256(image) != crate::menu_lighting::REVIEWED_IMAGE
        || [&origin.source, &origin.edition, &origin.version]
            .iter()
            .any(|s| s.trim().is_empty())
    {
        return Err(fail("unsupported client identity"));
    }
    let pe = Pe::parse(
        image,
        RuleInputBudget {
            image_bytes: 32 << 20,
            profile_bytes: 64 << 10,
            sections: 96,
        },
    )
    .map_err(|e| fail(&e.to_string()))?;
    decode_health_bar_rules(|va, len, code| {
        pe.read_from(va, code)
            .map_err(|e| e.to_string())?
            .get(..len)
            .ok_or_else(|| "truncated health bar instruction/data record".into())
            .map(<[u8]>::to_vec)
    })
    .map_err(|e| fail(&e))
}

fn decode_health_bar_rules(
    mut read: impl FnMut(u32, usize, bool) -> Result<Vec<u8>, String>,
) -> Result<HealthBarRules, String> {
    let imm_f32 = |read: &mut dyn FnMut(u32, usize, bool) -> Result<Vec<u8>, String>,
                   va: u32,
                   prefix: &[u8]|
     -> Result<f32, String> {
        let bytes = read(va, prefix.len() + 4, true)?;
        if !bytes.starts_with(prefix) {
            return Err(format!("unsupported instruction at {va:#x}"));
        }
        let val = f32::from_le_bytes(bytes[prefix.len()..].try_into().unwrap());
        if !val.is_finite() {
            return Err(format!("non-finite immediate at {va:#x}"));
        }
        Ok(val)
    };
    let mem_f32 = |read: &mut dyn FnMut(u32, usize, bool) -> Result<Vec<u8>, String>,
                   va: u32,
                   prefix: &[u8]|
     -> Result<f32, String> {
        let ins = read(va, prefix.len() + 4, true)?;
        if !ins.starts_with(prefix) {
            return Err(format!("unsupported instruction at {va:#x}"));
        }
        let ptr = u32::from_le_bytes(ins[prefix.len()..].try_into().unwrap());
        let val = f32::from_le_bytes(read(ptr, 4, false)?.try_into().unwrap());
        if !val.is_finite() {
            return Err(format!("non-finite operand at {ptr:#x}"));
        }
        Ok(val)
    };
    let default_width = imm_f32(&mut read, 0x5fb15f, &[0xc7, 0x04, 0x24])?;
    let height = imm_f32(&mut read, 0x5fb16f, &[0xc7, 0x04, 0x24])?;
    let scale_mul = mem_f32(&mut read, 0x5fb32d, &[0xf3, 0x0f, 0x59, 0x05])?;
    let border_inset = mem_f32(&mut read, 0x621a00, &[0xf3, 0x0f, 0x10, 0x05])?;
    let high_threshold = mem_f32(&mut read, 0x65cdd0, &[0x0f, 0x10, 0x0d])?;
    let mid_offset = mem_f32(&mut read, 0x65cdf7, &[0xf3, 0x0f, 0x5c, 0x0d])?;
    let channel_max = mem_f32(&mut read, 0x65cdff, &[0xf3, 0x0f, 0x10, 0x05])?;
    let low_threshold = mem_f32(&mut read, 0x65ce1c, &[0x0f, 0x2f, 0x05])?;
    let low_divisor = mem_f32(&mut read, 0x65ce30, &[0xf3, 0x0f, 0x5e, 0x05])?;
    let key_at = |read: &mut dyn FnMut(u32, usize, bool) -> Result<Vec<u8>, String>,
                  slot_va: u32|
     -> Result<String, String> {
        let ptr = u32::from_le_bytes(read(slot_va, 4, false)?.try_into().unwrap());
        let raw = read(ptr, 64, false)?;
        let end = raw
            .iter()
            .position(|&b| b == 0)
            .ok_or_else(|| format!("unterminated skin key at {ptr:#x}"))?;
        let text =
            std::str::from_utf8(&raw[..end]).map_err(|_| format!("non-utf8 key at {ptr:#x}"))?;
        if text.is_empty() {
            return Err(format!("empty skin key at {ptr:#x}"));
        }
        Ok(text.to_string())
    };
    let mana_fill_key = key_at(&mut read, 0xe945e0)?;
    let hp_fill_key = key_at(&mut read, 0xe945f4)?;
    let alpha_ins = read(0x621ae6, 4, true)?;
    if alpha_ins[..3] != [0xc6, 0x45, 0x0b] {
        return Err("unsupported mana alpha instruction at 0x621ae6".into());
    }
    let mana_a = alpha_ins[3];
    let mana_ins = read(0x621afa, 10, true)?;
    if mana_ins[..4] != [0x66, 0xc7, 0x45, 0x09] || mana_ins[6..9] != [0xc6, 0x45, 0x08] {
        return Err("unsupported mana colour instruction at 0x621afa".into());
    }
    let mana_colour = [mana_ins[5], mana_ins[4], mana_ins[9], mana_a];
    let hp_above_mana = imm_f32(&mut read, 0x5feb70, &[0xc7, 0x44, 0x24, 0x04])?;
    let tallest = mem_f32(&mut read, 0x67df1b, &[0x0f, 0x2f, 0x0d])?;
    let head_clearance = mem_f32(&mut read, 0x67df24, &[0xf3, 0x0f, 0x58, 0x0d])?;
    let unmeasured_height = imm_f32(&mut read, 0x67df36, &[0xc7, 0x83, 0xd8, 0x04, 0, 0])?;
    let sight_aim = mem_f32(&mut read, 0x5f6297, &[0xf3, 0x0f, 0x59, 0x15])?;
    let sight_reach = mem_f32(&mut read, 0x5f62e7, &[0xf3, 0x0f, 0x59, 0x05])?;
    if [
        default_width,
        height,
        scale_mul,
        low_divisor,
        channel_max,
        tallest,
        unmeasured_height,
    ]
    .iter()
    .any(|v| *v <= 0.0)
        || border_inset < 0.0
        || hp_above_mana < 0.0
        || head_clearance < 0.0
        || !(0.0..=1.0).contains(&sight_aim)
        || !(0.0..=1.0).contains(&sight_reach)
        || !(0.0..=1.0).contains(&low_threshold)
        || !(low_threshold..=1.0).contains(&high_threshold)
        || !(0.0..=1.0).contains(&mid_offset)
    {
        return Err("invalid health bar operand".into());
    }
    Ok(HealthBarRules {
        default_width,
        height,
        scale_mul,
        border_inset,
        high_threshold,
        low_threshold,
        mid_offset,
        low_divisor,
        channel_max,
        hp_fill_key,
        mana_fill_key,
        mana_colour,
        hp_above_mana,
        head_clearance,
        tallest,
        unmeasured_height,
        sight_reach,
        sight_aim,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn origin() -> AssetIdentity {
        AssetIdentity {
            source: "synthetic:dialog-layout".into(),
            edition: "synthetic".into(),
            version: "fixture".into(),
        }
    }
    fn fixture(gap: f32, min: f32) -> std::collections::BTreeMap<u32, Vec<u8>> {
        let mut map = std::collections::BTreeMap::new();
        for (index, (va, opcode, value)) in [
            (0x649bc5, [0xf3, 0x0f, 0x58, 0x05], 0.006),
            (0x649bcd, [0xf3, 0x0f, 0x58, 0x05], gap),
            (0x649bd5, [0xf3, 0x0f, 0x58, 0x05], 0.02),
            (0x649c5c, [0xf3, 0x0f, 0x10, 0x05], min),
            (0x649cc3, [0xf3, 0x0f, 0x58, 0x05], 0.04),
            (0x649cf0, [0xf3, 0x0f, 0x59, 0x05], 0.5),
        ]
        .into_iter()
        .enumerate()
        {
            let address = 0x1000 + index as u32 * 16;
            let mut instruction = opcode.to_vec();
            instruction.extend(address.to_le_bytes());
            map.insert(va, instruction);
            map.insert(address, value.to_le_bytes().to_vec());
        }
        let mut instruction = vec![0xdd, 0x05];
        instruction.extend(0x2000u32.to_le_bytes());
        map.insert(0x649c98, instruction);
        map.insert(0x2000, 0.04f64.to_le_bytes().to_vec());
        for (va, value) in [
            (0x649c78, -0.02f32),
            (0x629277, -0.009),
            (0x62929a, -0.024),
            (0x6292ec, -gap),
        ] {
            let mut instruction = vec![0xc7, 0x44, 0x24, 0x04];
            instruction.extend(value.to_le_bytes());
            map.insert(va, instruction);
        }
        map
    }
    fn rules(map: &std::collections::BTreeMap<u32, Vec<u8>>) -> Result<Rules, String> {
        Rules::decode(origin(), sha256(b"synthetic"), |va, len, _| {
            map.get(&va)
                .and_then(|v| v.get(..len))
                .map(<[u8]>::to_vec)
                .ok_or_else(|| "missing synthetic window".into())
        })
    }
    #[test]
    fn geometry_tracks_mutated_instruction_operands_and_rounding() {
        let a = rules(&fixture(0.002, 0.08)).unwrap();
        let b = rules(&fixture(0.007, 0.12)).unwrap();
        assert_eq!(a.geometry(None, 0.03, 0).unwrap().height, 0.08);
        assert_eq!(b.geometry(None, 0.03, 0).unwrap().height, 0.12);
        let ga = a.geometry(Some(0.015), 0.03, 3).unwrap();
        let gb = b.geometry(Some(0.015), 0.03, 3).unwrap();
        assert_ne!(ga.button_step, gb.button_step);
        assert_ne!(ga.height, gb.height);
        assert_eq!(ga.first_button_top, ga.caption_top + 0.015 + 0.009);
        assert!(a.geometry(Some(f32::NAN), 0.03, 1).is_err());
        assert!(a.geometry(None, 0., 1).is_err());
    }
    #[test]
    fn present_zero_caption_keeps_caption_relations_distinct_from_absent() {
        let rules = rules(&fixture(0.002, 0.08)).unwrap();
        let present = rules.geometry(Some(0.), 0.03, 1).unwrap();
        let absent = rules.geometry(None, 0.03, 1).unwrap();
        assert_eq!(
            present.first_button_top,
            present.caption_top + rules.caption_button_gap
        );
        assert_eq!(absent.first_button_top, rules.empty_button_top);
        assert_ne!(present.first_button_top, absent.first_button_top);
        assert!(rules.geometry(Some(-0.001), 0.03, 1).is_err());
    }
    #[test]
    fn malformed_instruction_shapes_and_source_values_refuse() {
        let mut map = fixture(0.002, 0.08);
        map.get_mut(&0x649bc5).unwrap()[0] = 0x90;
        assert!(rules(&map).is_err());
        let mut map = fixture(0.002, 0.08);
        map.insert(0x1000, f32::NAN.to_le_bytes().to_vec());
        assert!(rules(&map).is_err());
        let mut map = fixture(0.002, 0.08);
        map.insert(0x2000, 0f64.to_le_bytes().to_vec());
        assert!(rules(&map).is_err());
        let mut map = fixture(0.002, 0.08);
        map.remove(&0x629277);
        assert!(rules(&map).is_err());
        assert!(
            Rules::reviewed_legacy(&[], origin())
                .unwrap_err()
                .contains("identity")
        );
    }
    #[test]
    #[ignore = "requires explicit PEACECRAFT3_DIALOG_LAYOUT_IMAGE containing the qualified local client"]
    fn local_original_dialog_layout_reads_qualified_operands() {
        let path =
            std::env::var_os("PEACECRAFT3_DIALOG_LAYOUT_IMAGE").expect("explicit local client");
        let image = std::fs::read(&path).unwrap();
        let rules = Rules::reviewed_legacy(
            &image,
            AssetIdentity {
                source: std::path::PathBuf::from(path).display().to_string(),
                edition: "selected local legacy".into(),
                version: "PE VERSIONINFO 1.29.2.9231".into(),
            },
        )
        .unwrap();
        assert_eq!(rules.image_sha256, sha256(&image));
        let g = rules.geometry(Some(0.015), 0.035, 2).unwrap();
        assert!(g.height > 0. && g.first_button_top > g.caption_top);
    }
    #[test]
    fn pause_dim_alpha_decodes_operands_and_refuses_invalid() {
        let build = |amb: f32, diff: f32, rgb: [f32; 3]| {
            let mut map = std::collections::BTreeMap::new();
            let mut a = vec![0xc7, 0x04, 0x24];
            a.extend(amb.to_le_bytes());
            a.extend([0x6a, 0x02]);
            map.insert(0x609692u32, a);
            let mut d = vec![0xc7, 0x04, 0x24];
            d.extend(diff.to_le_bytes());
            d.extend([0x6a, 0x03]);
            map.insert(0x6096aa, d);
            let col_va = 0x3000u32;
            let mut c = vec![0x68];
            c.extend(col_va.to_le_bytes());
            c.extend([0x6a, 0x00]);
            map.insert(0x6096be, c);
            let mut col = Vec::new();
            for v in rgb {
                col.extend(v.to_le_bytes());
            }
            map.insert(col_va, col);
            map
        };
        let eval = |map: std::collections::BTreeMap<u32, Vec<u8>>| {
            decode_pause_dim_alpha(|va, len, _| {
                map.get(&va)
                    .filter(|b| b.len() >= len)
                    .map(|b| b[..len].to_vec())
                    .ok_or_else(|| "missing".into())
            })
        };
        assert_eq!(eval(build(0.75, 0.0, [0.5, 0.5, 0.5])).unwrap(), 0.625);
        assert_eq!(eval(build(0.5, 0.0, [0.4, 0.4, 0.4])).unwrap(), 0.8);
        assert!(eval(build(0.75, 0.25, [0.5, 0.5, 0.5])).is_err());
        assert!(eval(build(0.75, 0.0, [0.5, 0.4, 0.5])).is_err());
        assert!(eval(build(1.5, 0.0, [0.5, 0.5, 0.5])).is_err());
        let mut bad = build(0.75, 0.0, [0.5, 0.5, 0.5]);
        bad.get_mut(&0x609692).unwrap()[0] = 0x90;
        assert!(eval(bad).is_err());
        assert!(pause_dim_alpha(&[], origin()).is_err());
    }
    #[test]
    #[ignore = "requires explicit PEACECRAFT3_DIALOG_LAYOUT_IMAGE containing the qualified local client"]
    fn local_original_pause_dim_alpha_reads_qualified_operand() {
        let path =
            std::env::var_os("PEACECRAFT3_DIALOG_LAYOUT_IMAGE").expect("explicit local client");
        let image = std::fs::read(&path).unwrap();
        let alpha = pause_dim_alpha(
            &image,
            AssetIdentity {
                source: std::path::PathBuf::from(path).display().to_string(),
                edition: "selected local legacy".into(),
                version: "PE VERSIONINFO 1.29.2.9231".into(),
            },
        )
        .unwrap();
        assert!((alpha - 0.625).abs() < 1e-6);
    }
    #[test]
    fn text_area_wrap_margin_decodes_and_refuses_invalid() {
        let build = |val: f32, opcode: [u8; 4]| {
            let mut map = std::collections::BTreeMap::new();
            let addr = 0x4000u32;
            let mut ins = opcode.to_vec();
            ins.extend(addr.to_le_bytes());
            map.insert(0x885cdau32, ins);
            map.insert(addr, val.to_le_bytes().to_vec());
            map
        };
        let eval = |map: std::collections::BTreeMap<u32, Vec<u8>>| {
            decode_text_area_wrap_margin(|va, len, _| {
                map.get(&va)
                    .filter(|b| b.len() >= len)
                    .map(|b| b[..len].to_vec())
                    .ok_or_else(|| "missing".into())
            })
        };
        assert_eq!(
            eval(build(0.0165, [0xf3, 0x0f, 0x5c, 0x0d])).unwrap(),
            0.0165
        );
        assert_eq!(eval(build(0.0, [0xf3, 0x0f, 0x5c, 0x0d])).unwrap(), 0.0);
        assert!(eval(build(-0.01, [0xf3, 0x0f, 0x5c, 0x0d])).is_err());
        assert!(eval(build(0.5, [0xf3, 0x0f, 0x5c, 0x0d])).is_err());
        assert!(eval(build(0.0165, [0x90, 0x90, 0x90, 0x90])).is_err());
        assert!(text_area_wrap_margin(&[], origin()).is_err());
    }
    #[test]
    #[ignore = "requires explicit PEACECRAFT3_DIALOG_LAYOUT_IMAGE containing the qualified local client"]
    fn local_original_text_area_wrap_margin_reads_qualified_operand() {
        let path =
            std::env::var_os("PEACECRAFT3_DIALOG_LAYOUT_IMAGE").expect("explicit local client");
        let image = std::fs::read(&path).unwrap();
        let margin = text_area_wrap_margin(
            &image,
            AssetIdentity {
                source: std::path::PathBuf::from(path).display().to_string(),
                edition: "selected local legacy".into(),
                version: "PE VERSIONINFO 1.29.2.9231".into(),
            },
        )
        .unwrap();
        assert!((margin - 0.0165).abs() < 1e-6);
    }
    #[test]
    fn campaign_list_layout_decodes_and_refuses_invalid() {
        let mut map = std::collections::BTreeMap::new();
        let put_f =
            |map: &mut std::collections::BTreeMap<u32, Vec<u8>>, va: u32, prefix: &[u8], v: f32| {
                let mut b = prefix.to_vec();
                b.extend(v.to_le_bytes());
                map.insert(va, b);
            };
        let put_s =
            |map: &mut std::collections::BTreeMap<u32, Vec<u8>>, va: u32, ptr: u32, s: &str| {
                let mut b = vec![0x68];
                b.extend(ptr.to_le_bytes());
                map.insert(va, b);
                let mut data = s.as_bytes().to_vec();
                data.resize(64, 0);
                map.insert(ptr, data);
            };
        let put_c =
            |map: &mut std::collections::BTreeMap<u32, Vec<u8>>, va: u32, ptr: u32, c: u32| {
                let mut b = vec![0x68];
                b.extend(ptr.to_le_bytes());
                map.insert(va, b);
                map.insert(ptr, c.to_le_bytes().to_vec());
            };
        put_f(&mut map, 0x557f69, &[0xc7, 0x04, 0x24], 0.28);
        put_f(&mut map, 0x557f82, &[0xc7, 0x04, 0x24], 0.375);
        put_f(&mut map, 0x557f9d, &[0xc7, 0x44, 0x24, 0x04], 0.0125);
        put_f(&mut map, 0x557fa7, &[0xc7, 0x04, 0x24], -0.01);
        put_f(
            &mut map,
            0x52b97d,
            &[0xc7, 0x86, 0x40, 0x02, 0x00, 0x00],
            0.02875,
        );
        put_f(
            &mut map,
            0x52b98c,
            &[0xc7, 0x86, 0x44, 0x02, 0x00, 0x00],
            0.00375,
        );
        put_f(&mut map, 0x52fa9b, &[0xc7, 0x04, 0x24], 0.032);
        put_f(&mut map, 0x52fab4, &[0xc7, 0x04, 0x24], 0.032);
        put_f(&mut map, 0x52fadf, &[0xc7, 0x04, 0x24], 0.001);
        put_f(&mut map, 0x52fc15, &[0xc7, 0x44, 0x24, 0x04], -0.003125);
        put_f(&mut map, 0x52fc1f, &[0xc7, 0x04, 0x24], 0.008);
        put_s(&mut map, 0x52fc3e, 0x5000, "CampaignItemHeader");
        put_s(&mut map, 0x52fc6c, 0x5100, "MasterFont");
        put_f(&mut map, 0x52fc88, &[0xc7, 0x45, 0xec], 0.001);
        put_f(&mut map, 0x52fc93, &[0xc7, 0x45, 0xf0], -0.001);
        let mut shd = vec![0xc7, 0x00];
        shd.extend(0xff000000u32.to_le_bytes());
        map.insert(0x52fc9a, shd);
        put_c(&mut map, 0x52fcbe, 0x5200, 0xfffcd312);
        put_s(&mut map, 0x52fd2b, 0x5300, "CampaignItemName");
        put_c(&mut map, 0x52fdab, 0x5400, 0xffd2d2d2);
        let eval = |m: &std::collections::BTreeMap<u32, Vec<u8>>| {
            decode_campaign_list_layout(|va, len, _| {
                m.get(&va)
                    .filter(|b| b.len() >= len)
                    .map(|b| b[..len].to_vec())
                    .ok_or_else(|| "missing".into())
            })
        };
        let layout = eval(&map).unwrap();
        assert_eq!(layout.list_width, 0.28);
        assert_eq!(layout.list_height, 0.375);
        assert_eq!(layout.list_offset, [-0.01, 0.0125]);
        assert_eq!(layout.row_height, 0.02875);
        assert_eq!(layout.row_gap, 0.00375);
        assert_eq!(layout.icon_size, [0.032, 0.032]);
        assert_eq!(layout.header_height_key, "CampaignItemHeader");
        assert_eq!(layout.name_height_key, "CampaignItemName");
        assert_eq!(layout.header_colour, 0xfffcd312);
        assert_eq!(layout.name_colour, 0xffd2d2d2);
        assert_eq!(layout.shadow_colour, 0xff000000);
        put_f(&mut map, 0x557f69, &[0xc7, 0x04, 0x24], 0.0);
        assert!(eval(&map).is_err());
        assert!(campaign_list_layout(&[], origin()).is_err());
    }
    #[test]
    #[ignore = "requires explicit PEACECRAFT3_DIALOG_LAYOUT_IMAGE containing the qualified local client"]
    fn local_original_campaign_list_layout_reads_qualified_operands() {
        let path =
            std::env::var_os("PEACECRAFT3_DIALOG_LAYOUT_IMAGE").expect("explicit local client");
        let image = std::fs::read(&path).unwrap();
        let layout = campaign_list_layout(
            &image,
            AssetIdentity {
                source: std::path::PathBuf::from(path).display().to_string(),
                edition: "selected local legacy".into(),
                version: "PE VERSIONINFO 1.29.2.9231".into(),
            },
        )
        .unwrap();
        assert_eq!(layout.header_height_key, "CampaignItemHeader");
        assert_eq!(layout.name_height_key, "CampaignItemName");
        assert_eq!(layout.header_colour, 0xfffcd312);
        assert_eq!(layout.name_colour, 0xffd2d2d2);
        assert!((layout.icon_size[0] - 0.032).abs() < 1e-6);
    }
    #[test]
    fn health_bar_rules_decode_and_compute_colour_ramp() {
        let mut map = std::collections::BTreeMap::new();
        let put_imm =
            |map: &mut std::collections::BTreeMap<u32, Vec<u8>>, va: u32, prefix: &[u8], v: f32| {
                let mut b = prefix.to_vec();
                b.extend(v.to_le_bytes());
                map.insert(va, b);
            };
        let put_mem = |map: &mut std::collections::BTreeMap<u32, Vec<u8>>,
                       va: u32,
                       prefix: &[u8],
                       ptr: u32,
                       v: f32| {
            let mut b = prefix.to_vec();
            b.extend(ptr.to_le_bytes());
            map.insert(va, b);
            map.insert(ptr, v.to_le_bytes().to_vec());
        };
        put_imm(&mut map, 0x5fb15f, &[0xc7, 0x04, 0x24], 0.03);
        put_imm(&mut map, 0x5fb16f, &[0xc7, 0x04, 0x24], 0.004);
        put_mem(
            &mut map,
            0x5fb32d,
            &[0xf3, 0x0f, 0x59, 0x05],
            0x6000,
            0.0005,
        );
        put_mem(&mut map, 0x621a00, &[0xf3, 0x0f, 0x10, 0x05], 0x6004, 0.001);
        put_mem(&mut map, 0x65cdd0, &[0x0f, 0x10, 0x0d], 0x6008, 0.6);
        put_mem(&mut map, 0x65cdf7, &[0xf3, 0x0f, 0x5c, 0x0d], 0x600c, 0.5);
        put_mem(&mut map, 0x65cdff, &[0xf3, 0x0f, 0x10, 0x05], 0x6010, 255.0);
        put_mem(&mut map, 0x65ce1c, &[0x0f, 0x2f, 0x05], 0x6014, 0.3);
        put_mem(&mut map, 0x65ce30, &[0xf3, 0x0f, 0x5e, 0x05], 0x6018, 0.8);
        put_imm(&mut map, 0x5feb70, &[0xc7, 0x44, 0x24, 0x04], 0.005);
        put_mem(&mut map, 0x67df1b, &[0x0f, 0x2f, 0x0d], 0x601c, 700.0);
        put_mem(&mut map, 0x67df24, &[0xf3, 0x0f, 0x58, 0x0d], 0x6020, 20.0);
        put_imm(&mut map, 0x67df36, &[0xc7, 0x83, 0xd8, 0x04, 0, 0], 300.0);
        put_mem(&mut map, 0x5f6297, &[0xf3, 0x0f, 0x59, 0x15], 0x6024, 0.4);
        put_mem(&mut map, 0x5f62e7, &[0xf3, 0x0f, 0x59, 0x05], 0x6028, 0.9);
        let mut put_key = |slot: u32, ptr: u32, text: &str| {
            map.insert(slot, ptr.to_le_bytes().to_vec());
            let mut b = text.as_bytes().to_vec();
            b.resize(64, 0);
            map.insert(ptr, b);
        };
        put_key(0xe945e0, 0x6100, "SimpleManaBarConsole");
        put_key(0xe945f4, 0x6200, "SimpleHpBarConsoleSmall");
        map.insert(0x621ae6, vec![0xc6, 0x45, 0x0b, 0xff]);
        map.insert(
            0x621afa,
            vec![0x66, 0xc7, 0x45, 0x09, 0x00, 0x00, 0xc6, 0x45, 0x08, 0xff],
        );
        let rules = decode_health_bar_rules(|va, len, _| {
            map.get(&va)
                .filter(|b| b.len() >= len)
                .map(|b| b[..len].to_vec())
                .ok_or_else(|| "missing".into())
        })
        .unwrap();
        assert_eq!(rules.hp_colour(1.0), [0, 255, 0, 255]);
        assert_eq!(rules.hp_colour(0.6), [255, 255, 0, 255]);
        assert_eq!(rules.hp_colour(0.0), [255, 0, 0, 255]);
        assert_eq!(rules.hp_colour(f32::NAN), [255, 0, 0, 255]);
        assert_eq!(rules.hp_colour(1.5), [0, 255, 0, 255]);
        assert_eq!(rules.hp_fill_key, "SimpleHpBarConsoleSmall");
        assert_eq!(rules.mana_fill_key, "SimpleManaBarConsole");
        assert_eq!(rules.mana_colour, [0, 0, 255, 255]);
        assert_eq!(rules.hp_above_mana, 0.005);
        assert_eq!([rules.sight_aim, rules.sight_reach], [0.4, 0.9]);
        // The clearance is added after the model's scale.
        assert_eq!(rules.unit_height([900., 50., 100.], 2.), 220.);
        // A model wider along Y than it is tall uses that width.
        assert_eq!(rules.unit_height([0., 150., 100.], 1.), 170.);
        assert_eq!(rules.unit_height([0., 0., 700.], 1.), 720.);
        assert_eq!(rules.unit_height([0., 0., 701.], 1.), 300.);
        assert_eq!(rules.unit_height([0., -5., -1.], 1.), 300.);
        assert_eq!(rules.unit_height([0.; 3], 1.), 20.);
        assert!(health_bar_rules(&[], origin()).is_err());
    }
    #[test]
    #[ignore = "requires explicit PEACECRAFT3_DIALOG_LAYOUT_IMAGE containing the qualified local client"]
    fn local_original_health_bar_rules_reads_qualified_operands() {
        let path =
            std::env::var_os("PEACECRAFT3_DIALOG_LAYOUT_IMAGE").expect("explicit local client");
        let image = std::fs::read(&path).unwrap();
        let rules = health_bar_rules(
            &image,
            AssetIdentity {
                source: std::path::PathBuf::from(path).display().to_string(),
                edition: "selected local legacy".into(),
                version: "PE VERSIONINFO 1.29.2.9231".into(),
            },
        )
        .unwrap();
        assert!((rules.default_width - 0.03).abs() < 1e-6);
        assert!((rules.height - 0.004).abs() < 1e-6);
        assert!((rules.scale_mul - 0.0005).abs() < 1e-7);
        assert!((rules.border_inset - 0.001).abs() < 1e-6);
        assert!((rules.high_threshold - 0.6).abs() < 1e-6);
        assert!((rules.low_threshold - 0.3).abs() < 1e-6);
        assert_eq!(rules.hp_fill_key, "SimpleHpBarConsoleSmall");
        assert_eq!(rules.mana_fill_key, "SimpleManaBarConsole");
        assert_eq!(rules.mana_colour, [0, 0, 255, 255]);
        assert_eq!(rules.hp_above_mana, rules.height);
        assert_eq!(
            [
                rules.head_clearance,
                rules.tallest,
                rules.unmeasured_height,
                rules.sight_aim,
                rules.sight_reach,
            ],
            [15., 800., 400., 0.5, 0.95]
        );
    }
}

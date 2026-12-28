//! Selected script literal and real-operator semantics, with image-derived data.
//! Unqualified number classes and literal spellings refuse explicitly.
use crate::camera_margins::SourceWindow;
use crate::neutral_player::{NeutralError, RuleInputBudget, Sha256Digest, sha256};
use crate::neutral_rule_input::Pe;
use crate::script_random::{profile::arithmetic_shapes, real};
use crate::scripts::AssetIdentity;
use pcx_script::{RealOps, Value, ast::BinOp};

#[path = "script_numeric_format.rs"]
mod formatting;
pub use formatting::Binding as FormatBinding;
#[path = "rectangle_clamp_rules.rs"]
pub mod rectangle_clamp;
#[path = "rectangle_motion_rules.rs"]
pub mod rectangle_motion;
#[path = "region_cell_rules.rs"]
pub mod region_cells;
#[path = "timer_query_rules.rs"]
pub mod timer_query;
#[path = "unit_race_table.rs"]
pub mod unit_race_table;

#[derive(Clone, Debug)]
pub struct Binding {
    pub origin: AssetIdentity,
    pub image_sha256: Sha256Digest,
    pub literal: SourceWindow,
    pub division: SourceWindow,
    pub reciprocal: SourceWindow,
    pub reciprocal_table: SourceWindow,
    pub equality: SourceWindow,
    pub equality_constant: SourceWindow,
    pub inequality: SourceWindow,
    pub math_sub: SourceWindow,
    pub math_add: SourceWindow,
    pub math_mul: SourceWindow,
    pub math_lzcnt: SourceWindow,
    pub math_i32_to_real: SourceWindow,
}

#[derive(Debug, thiserror::Error)]
#[error("script numeric {source_context}: {problem}")]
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
    #[error("unsupported selected numeric encoding or call relationship")]
    Shape,
    #[error("native game clock: {0}")]
    GameClock(String),
}

#[derive(Debug)]
pub struct NumericPolicy {
    binding: Binding,
    table: Vec<u32>,
    index_shift: u32,
    equality_threshold: f32,
    literal_bytes: usize,
    math: Option<crate::script_math::ScriptMath>,
    formatting: Option<formatting::Formatter>,
    timer_queries: Option<timer_query::Rules>,
    native_clock: Option<crate::native_game_clock::Rules>,
    rectangle_clamp: Option<rectangle_clamp::Rules>,
    rectangle_motion: Option<rectangle_motion::Rules>,
    region_cells: Option<region_cells::Rules>,
    unit_race_table: Option<unit_race_table::UnitRaceTable>,
}

fn word(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}
fn call(bytes: &[u8], base: u32, at: usize) -> Option<u32> {
    (bytes.get(at) == Some(&0xe8)).then_some(())?;
    Some(
        base.wrapping_add(at as u32)
            .wrapping_add(5)
            .wrapping_add(word(bytes, at + 1)?),
    )
}
fn at(bytes: &[u8], offset: usize, expected: &[u8]) -> bool {
    bytes.get(offset..offset.saturating_add(expected.len())) == Some(expected)
}

impl NumericPolicy {
    /// Bind reviewed roles in one complete image. `literal_bytes` bounds each conversion.
    pub fn read(
        image: &[u8],
        binding: Binding,
        budget: RuleInputBudget,
        literal_bytes: usize,
    ) -> Result<Self, Error> {
        let fail = |problem| Error {
            source_context: binding.origin.source.clone(),
            problem,
        };
        let windows = [
            &binding.literal,
            &binding.division,
            &binding.reciprocal,
            &binding.reciprocal_table,
            &binding.equality,
            &binding.equality_constant,
            &binding.inequality,
            &binding.math_sub,
            &binding.math_add,
            &binding.math_mul,
            &binding.math_lzcnt,
            &binding.math_i32_to_real,
        ];
        if literal_bytes == 0
            || image.len() > budget.image_bytes
            || windows.iter().map(|w| u64::from(w.len)).sum::<u64>() > budget.profile_bytes as u64
        {
            return Err(fail(Problem::Budget));
        }
        if [
            &binding.origin.edition,
            &binding.origin.version,
            &binding.origin.source,
        ]
        .iter()
        .any(|s| s.trim().is_empty())
            || sha256(image) != binding.image_sha256
        {
            return Err(fail(Problem::Identity));
        }
        for (index, left) in windows.iter().enumerate() {
            let Some(end) = left.va.checked_add(left.len) else {
                return Err(fail(Problem::Shape));
            };
            if windows[index + 1..].iter().any(|right| {
                right
                    .va
                    .checked_add(right.len)
                    .is_none_or(|right_end| left.va < right_end && right.va < end)
            }) {
                return Err(fail(Problem::Shape));
            }
        }
        let pe = Pe::parse(image, budget).map_err(|e| fail(Problem::Image(e)))?;
        let open = |window: &SourceWindow, code| {
            pe.window(window, code).map_err(|e| fail(Problem::Image(e)))
        };
        let literal = open(&binding.literal, true)?;
        let division = open(&binding.division, true)?;
        let reciprocal = open(&binding.reciprocal, true)?;
        let equality = open(&binding.equality, true)?;
        let inequality = open(&binding.inequality, true)?;
        let constant = open(&binding.equality_constant, false)?;
        let table = open(&binding.reciprocal_table, false)?;
        if !arithmetic_shapes(
            open(&binding.math_sub, true)?,
            open(&binding.math_add, true)?,
            open(&binding.math_mul, true)?,
            open(&binding.math_lzcnt, true)?,
            open(&binding.math_i32_to_real, true)?,
            binding.math_i32_to_real.va,
            binding.math_lzcnt.va,
        ) || !literal_shape(literal, &binding)
            || division.len() != 57
            || !at(
                division,
                0,
                &[0x55, 0x8b, 0xec, 0x8b, 0x4d, 0x10, 0x56, 0x8b, 0x75, 0x0c],
            )
            || !at(division, 10, &[0x8b, 0x06, 0x3b, 0x01, 0x74, 0x1d])
            || call(division, binding.division.va, 0x15) != Some(binding.reciprocal.va)
            || call(division, binding.division.va, 0x20) != Some(binding.math_mul.va)
            || !at(division, 0x31, &[0xc7, 0x00, 0, 0, 0x80, 0x3f, 0x5d, 0xc3])
            || equality.len() != 53
            || call(equality, binding.equality.va, 14) != Some(binding.math_sub.va)
            || !at(equality, 19, &[0xf3, 0x0f, 0x10, 0x05])
            || word(equality, 23) != Some(binding.equality_constant.va)
            || !at(equality, 32, &[0x25, 0xff, 0xff, 0xff, 0x7f])
            || !at(equality, 42, &[0x0f, 0x2f, 0x45, 0xfc, 0x0f, 0x97, 0xc0])
            || inequality.len() != 162
            || !at(inequality, 0, &[0x0f, 0xb6, 0x47, 0x01])
            || !at(inequality, 0x21, &[0x3b, 0x44, 0xcb, 0x70])
            || !at(inequality, 0x80, &[0x0f, 0x95, 0xc2])
            || constant.len() != 4
        {
            return Err(fail(Problem::Shape));
        }
        let (index_shift, table_va) =
            reciprocal_shape(reciprocal).ok_or_else(|| fail(Problem::Shape))?;
        let entries = (1usize << (23 - index_shift)) + 1;
        if table_va != binding.reciprocal_table.va || table.len() != entries * 4 {
            return Err(fail(Problem::Shape));
        }
        let equality_threshold = f32::from_bits(word(constant, 0).unwrap());
        if !equality_threshold.is_finite() || equality_threshold < 0.0 {
            return Err(fail(Problem::Shape));
        }
        let mut values = Vec::new();
        values
            .try_reserve_exact(entries)
            .map_err(|_| fail(Problem::Budget))?;
        values.extend(
            table
                .as_chunks::<4>()
                .0
                .iter()
                .map(|c| u32::from_le_bytes(*c)),
        );
        Ok(Self {
            binding,
            table: values,
            index_shift,
            equality_threshold,
            literal_bytes,
            math: None,
            formatting: None,
            timer_queries: None,
            native_clock: None,
            rectangle_clamp: None,
            rectangle_motion: None,
            region_cells: None,
            unit_race_table: None,
        })
    }

    pub fn origin(&self) -> &AssetIdentity {
        &self.binding.origin
    }
    pub fn with_formatting(
        mut self,
        image: &[u8],
        binding: &FormatBinding,
        budget: RuleInputBudget,
    ) -> Result<Self, Error> {
        self.formatting = Some(formatting::Formatter::read(
            image,
            binding,
            &self.binding,
            budget,
        )?);
        Ok(self)
    }
    pub fn image_sha256(&self) -> &Sha256Digest {
        &self.binding.image_sha256
    }

    pub(crate) fn integer_initializer(&self, bytes: &[u8], base: u32) -> Option<(u32, f32)> {
        let (value, at) = match bytes {
            [0x6a, value, ..] => (i32::from(*value as i8), 2),
            [0x68, a, b, c, d, ..] => (i32::from_le_bytes([*a, *b, *c, *d]), 5),
            _ => return None,
        };
        if bytes.len() != at + 14
            || bytes[at] != 0x68
            || call(bytes, base, at + 5) != Some(self.binding.math_i32_to_real.va)
            || bytes[at + 10..] != [0x83, 0xc4, 8, 0xc3]
        {
            return None;
        }
        Some((word(bytes, at + 1)?, self.integer(value).ok()?))
    }

    /// Attach the selected math routines read from the same reviewed image.
    pub fn with_math(
        mut self,
        image: &[u8],
        binding: &crate::script_math::Binding,
        budget: RuleInputBudget,
    ) -> Result<Self, Error> {
        self.math = Some(crate::script_math::ScriptMath::read(
            image, binding, &self, budget,
        )?);
        Ok(self)
    }
    pub fn math(&self) -> Option<&crate::script_math::ScriptMath> {
        self.math.as_ref()
    }
    /// Attach query arithmetic without changing the caller's delivery clock.
    pub fn with_timer_queries(
        mut self,
        image: &[u8],
        binding: &timer_query::Binding,
        budget: RuleInputBudget,
    ) -> Result<Self, Error> {
        self.timer_queries = Some(timer_query::Rules::read(image, binding, &self, budget)?);
        Ok(self)
    }
    pub(crate) fn timer_queries(&self) -> Option<&timer_query::Rules> {
        self.timer_queries.as_ref()
    }
    /// Bind the general game-queue producer independently of ability admission.
    pub fn with_native_game_clock(
        mut self,
        image: &[u8],
        budget: RuleInputBudget,
    ) -> Result<Self, Error> {
        self.native_clock = Some(
            crate::native_game_clock::Rules::read(image, &self, budget).map_err(|problem| {
                Error {
                    source_context: self.origin().source.clone(),
                    problem: Problem::GameClock(problem),
                }
            })?,
        );
        Ok(self)
    }
    #[cfg(any(test, feature = "test-fixtures"))]
    pub fn with_native_game_clock_fixture(
        mut self,
        rules: crate::native_game_clock::Rules,
    ) -> Self {
        self.native_clock = Some(rules);
        self
    }
    pub(crate) fn native_game_clock(&self) -> Option<crate::native_game_clock::Rules> {
        self.native_clock.clone()
    }
    /// Attach the `UnitData.slk` `race` string to `Hrace;` enumerand table.
    pub fn with_unit_race_table(
        mut self,
        image: &[u8],
        binding: &unit_race_table::Binding,
        budget: RuleInputBudget,
    ) -> Result<Self, Error> {
        self.unit_race_table = Some(unit_race_table::UnitRaceTable::read(
            image, binding, &self, budget,
        )?);
        Ok(self)
    }
    pub(crate) fn unit_race_table(&self) -> Option<&unit_race_table::UnitRaceTable> {
        self.unit_race_table.as_ref()
    }
    #[cfg(test)]
    pub(crate) fn with_test_unit_race_table(
        mut self,
        table: unit_race_table::UnitRaceTable,
    ) -> Self {
        self.unit_race_table = Some(table);
        self
    }
    pub(crate) fn equality_threshold(&self) -> f32 {
        self.equality_threshold
    }
    pub(crate) fn multiplication_va(&self) -> u32 {
        self.binding.math_mul.va
    }
    pub(crate) fn division_va(&self) -> u32 {
        self.binding.division.va
    }
    pub(crate) fn addition_va(&self) -> u32 {
        self.binding.math_add.va
    }
    pub(crate) fn subtraction_va(&self) -> u32 {
        self.binding.math_sub.va
    }
    pub(crate) fn reciprocal_va(&self) -> u32 {
        self.binding.reciprocal.va
    }
    pub(crate) fn leading_zeros_va(&self) -> u32 {
        self.binding.math_lzcnt.va
    }
    pub(crate) fn equality_constant_va(&self) -> u32 {
        self.binding.equality_constant.va
    }

    /// The shared division helper: equal operands give one, else a reciprocal product.
    /// A zero divisor is refused first, so `0/0` never takes the equal shortcut.
    pub(crate) fn division(&self, left: u32, right: u32) -> Result<u32, real::MathError> {
        if f32::from_bits(right) == 0.0 {
            return Err(real::MathError::Unsupported);
        }
        if left == right {
            return Ok(1.0f32.to_bits());
        }
        real::mul(left, self.reciprocal(right))
    }

    pub(crate) fn positive_remainder_shape(&self, bytes: &[u8], base: u32) -> bool {
        word(bytes, 0x33) == Some(self.binding.reciprocal_table.va)
            && word(bytes, 0x3e) == self.binding.reciprocal_table.va.checked_add(4)
            && at(bytes, 0x8b, &[0x83, 0xe9, 0x7f])
            && at(bytes, 0x95, &[0x83, 0xf9, 0x17])
            && at(
                bytes,
                0x9a,
                &[0x83, 0xc1, 8, 0xb8, 0, 0, 0, 0x80, 0xd3, 0xf8, 0x23, 0xc2],
            )
            && [
                (0x79, self.binding.math_mul.va),
                (0xb2, self.binding.math_sub.va),
                (0xcf, self.binding.math_mul.va),
                (0xfb, self.binding.math_sub.va),
            ]
            .iter()
            .all(|&(offset, target)| call(bytes, base, offset) == Some(target))
    }

    /// The admitted nonnegative branch of the native fractional reciprocal product.
    pub(crate) fn positive_remainder(&self, left: u32, right: u32) -> Result<u32, real::MathError> {
        let l = f32::from_bits(left);
        let r = f32::from_bits(right);
        real::from_f32(l)?;
        real::from_f32(r)?;
        if l < 0.0 || r <= 0.0 {
            return Err(real::MathError::Unsupported);
        }
        let q = real::mul(left, self.reciprocal(right))?;
        let exponent = ((q >> 23) & 0xff) as i32 - 127;
        let fractional = if exponent < 0 {
            q
        } else if exponent < 23 {
            let integer = q & ((i32::MIN >> (exponent + 8)) as u32);
            real::sub(q, integer)?
        } else {
            0
        };
        let remainder = real::mul(fractional, right)?;
        if f32::from_bits(remainder) >= r {
            real::sub(remainder, right)
        } else {
            Ok(remainder)
        }
    }

    pub(crate) fn reciprocal(&self, right: u32) -> u32 {
        let fraction = right & 0x7f_ffff;
        let index = (fraction >> self.index_shift) as usize;
        let repeated = fraction.wrapping_shl(32 - self.index_shift);
        let mut interpolation = repeated;
        interpolation |= interpolation >> self.index_shift;
        interpolation = repeated | (interpolation >> self.index_shift);
        let difference = self.table[index].wrapping_sub(self.table[index + 1]);
        let high = ((u64::from(interpolation) * u64::from(difference)) >> 32) as u32;
        let magnitude = self.table[index]
            .wrapping_sub(high)
            .wrapping_sub(right & 0x7f80_0000)
            .wrapping_add((2 * 127 - 1) << 23);
        if (magnitude.wrapping_sub(1 << 23) as i32) < 0 {
            0
        } else {
            magnitude | (right & (1 << 31))
        }
    }

    fn runtime_error(&self, why: impl std::fmt::Display) -> String {
        format!("script numeric {}: {why}", self.binding.origin.source)
    }
}

fn literal_shape(bytes: &[u8], binding: &Binding) -> bool {
    bytes.len() == 238
        && at(
            bytes,
            0,
            &[0x55, 0x8b, 0xec, 0x83, 0xec, 0x18, 0x53, 0x56, 0x57],
        )
        && at(bytes, 0x24, &[0x80, 0xf9, b'.', 0x74])
        && at(
            bytes,
            0x2d,
            &[
                0x8d, 0x1c, 0x9b, 0x0f, 0xbe, 0xc9, 0x8d, 0x5b, 0xe8, 0x8d, 0x1c, 0x59,
            ],
        )
        && at(bytes, 0x76, &[0x8d, 0x1c, 0x9b, 0x8d, 0x3c, 0xbf])
        && [
            (0x43, binding.math_i32_to_real.va),
            (0x98, binding.math_i32_to_real.va),
            (0xa8, binding.math_i32_to_real.va),
            (0xb5, binding.division.va),
            (0xc3, binding.math_i32_to_real.va),
            (0xd0, binding.math_add.va),
        ]
        .iter()
        .all(|(at, target)| call(bytes, binding.literal.va, *at) == Some(*target))
        && bytes.ends_with(&[0x8b, 0xe5, 0x5d, 0xc3])
}

fn reciprocal_shape(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() != 103
        || !at(bytes, 0, &[0x55, 0x8b, 0xec, 0x8b, 0x45, 0x0c, 0x56, 0x57])
        || !at(bytes, 0x19, &[0xc1, 0xea])
        || !at(bytes, 0x24, &[0x8b, 0x34, 0x95])
        || !at(bytes, 0x2f, &[0x2b, 0x0c, 0x95])
        || !at(bytes, 0x36, &[0xf7, 0xe1])
        || !at(bytes, 0x4c, &[0x81, 0xc6])
        || word(bytes, 0x4e)? != (2 * 127 - 1) << 23
        || !bytes.ends_with(&[0x89, 0x08, 0x5e, 0x5d, 0xc3])
    {
        return None;
    }
    let shift = u32::from(bytes[0x1b]);
    if !(11..=23).contains(&shift)
        || u32::from(bytes[0x16]) != 32 - shift
        || u32::from(bytes[0x1e]) != shift
        || u32::from(bytes[0x23]) != shift
    {
        return None;
    }
    let table = word(bytes, 0x27)?;
    (word(bytes, 0x32)? == table.checked_add(4)?).then_some((shift, table))
}

impl RealOps for NumericPolicy {
    fn real_to_string(
        &self,
        value: f32,
        width_precision: Option<(i32, i32)>,
    ) -> Result<String, String> {
        self.formatting
            .as_ref()
            .ok_or_else(|| self.runtime_error("real formatter is not admitted"))?
            .render(value, width_precision)
            .map_err(|why| self.runtime_error(why))
    }
    fn literal(&self, spelling: &str) -> Result<f32, String> {
        if spelling.len() > self.literal_bytes {
            return Err(self.runtime_error("over-budget real literal"));
        }
        let (whole, fractional) = spelling
            .split_once('.')
            .ok_or_else(|| self.runtime_error("unsupported real literal spelling"))?;
        if (whole.is_empty() && fractional.is_empty())
            || !whole
                .bytes()
                .chain(fractional.bytes())
                .all(|b| b.is_ascii_digit())
        {
            return Err(self.runtime_error("unsupported or over-budget real literal"));
        }
        // Native literal conversion (`0x8df660`) accumulates the whole digits,
        // fractional digits and the power-of-ten denominator with 32-bit
        // wrapping `lea` arithmetic (`10 * n - 0x30 + c`), so a shipped literal
        // such as `4294967296.0` (Orc01 `SetSoundPitch`) wraps to `0.0`.
        // A denominator that wraps to zero (32+ fractional digits) is refused
        // by the shared division helper below.
        let accumulate = |s: &str| -> i32 {
            s.bytes().fold(0i32, |n, b| {
                n.wrapping_mul(10).wrapping_add(i32::from(b - b'0'))
            })
        };
        let fractional_value = accumulate(fractional);
        let whole_value = accumulate(whole);
        let denominator = fractional.bytes().fold(1i32, |n, _| n.wrapping_mul(10));
        let result = (|| {
            let fractional = self.division(
                real::from_i32(fractional_value)?,
                real::from_i32(denominator)?,
            )?;
            real::add(real::from_i32(whole_value)?, fractional)
        })()
        .map_err(|why: real::MathError| self.runtime_error(why))?;
        Ok(f32::from_bits(result))
    }
    fn integer(&self, value: i32) -> Result<f32, String> {
        real::from_i32(value)
            .map(f32::from_bits)
            .map_err(|why| self.runtime_error(why))
    }
    fn real_to_int(&self, value: f32) -> Result<i32, String> {
        real::truncate(value.to_bits()).map_err(|why| self.runtime_error(why))
    }
    /// Native `S2R` (`Warcraft III.exe` 1.29.2.9231 `0x4a5870` -> `0x9a1760`):
    /// optional sign without leading whitespace skipping, up to 9 significant
    /// decimal digits, terminator on space/semicolon/tab/second dot/non-digit,
    /// scaled by binary-exponentiated `10.0` (`0x9a1ca0`) and software division
    /// or multiplication.
    fn string_to_real(&self, bytes: &[u8]) -> Result<f32, String> {
        let mut i = 0;
        let sign: i32 = match bytes.get(i).copied() {
            Some(b'-') => {
                i += 1;
                -1
            }
            Some(b'+') => {
                i += 1;
                1
            }
            _ => 1,
        };
        let mut mantissa: i32 = 0;
        let mut sig_digits: i32 = 0;
        let mut started_sig = false;
        let mut scale_exp: i32 = 0;
        let mut seen_dot = false;
        let mut step: i32 = 0;

        while let Some(&b) = bytes.get(i) {
            i += 1;
            if matches!(b, b' ' | b';' | b'\t') {
                break;
            }
            if b.is_ascii_digit() {
                let inc = if !started_sig && b == b'0' { 0 } else { 1 };
                started_sig = inc != 0;
                sig_digits = sig_digits.saturating_add(inc);
                if sig_digits <= 9 {
                    scale_exp = scale_exp
                        .checked_add(step)
                        .ok_or_else(|| self.runtime_error("S2R exponent overflow"))?;
                    mantissa = mantissa * 10 + i32::from(b - b'0');
                } else {
                    if sig_digits == 10 {
                        step -= 1;
                    }
                    scale_exp = scale_exp
                        .checked_add(step)
                        .ok_or_else(|| self.runtime_error("S2R exponent overflow"))?;
                }
            } else if b == b'.' && !seen_dot {
                seen_dot = true;
                step += 1;
            } else {
                break;
            }
        }

        let signed = mantissa.wrapping_mul(sign);
        let base = if signed == 0 {
            0u32
        } else {
            real::from_i32(signed).map_err(|why| self.runtime_error(why))?
        };
        let pow10 = |exp: i32| -> Result<u32, real::MathError> {
            // `10^39 > f32::MAX` always overflows binary32.
            if exp > 38 {
                return Err(real::MathError::Unsupported);
            }
            let mut factor = 10.0f32.to_bits();
            let mut acc = 1.0f32.to_bits();
            let mut n = exp;
            while n != 0 {
                if (n & 1) != 0 {
                    acc = real::mul(acc, factor)?;
                }
                n >>= 1;
                if n != 0 {
                    factor = real::mul(factor, factor)?;
                }
            }
            Ok(acc)
        };
        let result = (|| -> Result<u32, real::MathError> {
            if scale_exp >= 0 {
                let divisor = pow10(scale_exp)?;
                self.division(base, divisor)
            } else {
                let neg_exp = scale_exp
                    .checked_neg()
                    .ok_or(real::MathError::Unsupported)?;
                let multiplier = pow10(neg_exp)?;
                real::mul(base, multiplier)
            }
        })()
        .map_err(|why| self.runtime_error(why))?;
        Ok(f32::from_bits(result))
    }
    fn binary(&self, op: BinOp, left: f32, right: f32) -> Result<Value, String> {
        let checked = |value| real::from_f32(value).map_err(|why| self.runtime_error(why));
        let (left_bits, right_bits) = (checked(left)?, checked(right)?);
        let result = match op {
            BinOp::Add => real::add(left_bits, right_bits),
            BinOp::Sub => real::sub(left_bits, right_bits),
            BinOp::Mul => real::mul(left_bits, right_bits),
            BinOp::Div => {
                // The VM rejects zero before entering the shared division helper.
                if right == 0.0 {
                    return Err(self.runtime_error("real division by zero"));
                }
                self.division(left_bits, right_bits)
            }
            BinOp::Eq => {
                return real::sub(left_bits, right_bits)
                    .map(|bits| {
                        Value::Bool(f32::from_bits(real::abs(bits)) < self.equality_threshold)
                    })
                    .map_err(|why| self.runtime_error(why));
            }
            BinOp::Ne => return Ok(Value::Bool(left_bits != right_bits)),
            BinOp::Lt => return Ok(Value::Bool(left < right)),
            BinOp::Le => return Ok(Value::Bool(left <= right)),
            BinOp::Gt => return Ok(Value::Bool(left > right)),
            BinOp::Ge => return Ok(Value::Bool(left >= right)),
            _ => return Err(self.runtime_error("unsupported real operator")),
        };
        result
            .map(|bits| Value::Real(f32::from_bits(bits)))
            .map_err(|why| self.runtime_error(why))
    }
}

#[cfg(test)]
#[path = "script_numeric_tests.rs"]
pub(crate) mod tests;

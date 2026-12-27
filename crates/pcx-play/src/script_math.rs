//! `SquareRoot`, `Atan2`, `Sin`, `Cos` and `Pow` as the reviewed client's software routines.
//! Code windows are fingerprinted; every coefficient, angle and loop bound is
//! read from the image through the addresses and immediates that code uses.
//! Runtime-initialized zero/one come from their reviewed static initializers.
use crate::camera_margins::SourceWindow;
use crate::neutral_player::{RuleInputBudget, Sha256Digest, sha256};
use crate::neutral_rule_input::Pe;
use crate::script_numeric::{Error, NumericPolicy, Problem};
use crate::script_random::real::{self, MathError};

const SIGN: u32 = 1 << 31;

#[derive(Clone, Debug)]
pub struct Binding {
    pub image_sha256: Sha256Digest,
    pub square_root_native: SourceWindow,
    pub arctangent2_native: SourceWindow,
    pub square_root: SourceWindow,
    pub integer_root: SourceWindow,
    pub arctangent2: SourceWindow,
    pub arctangent: SourceWindow,
    pub zero_initializer: SourceWindow,
    pub one_initializer: SourceWindow,
    /// Absent leaves `Sin` and `Cos` unsupported.
    pub trig: Option<TrigBinding>,
    /// Absent leaves `Pow` unsupported.
    pub pow: Option<PowBinding>,
}

/// The software power routine, its natural-log/exponential helpers and native wrapper.
#[derive(Clone, Debug)]
pub struct PowBinding {
    pub pow_native: SourceWindow,
    pub soft_pow: SourceWindow,
    pub int_pow: SourceWindow,
    pub soft_ln: SourceWindow,
    pub ln_poly: SourceWindow,
    pub soft_exp: SourceWindow,
    pub exp_pos: SourceWindow,
    pub truncate: SourceWindow,
    pub neg_one_initializer: SourceWindow,
}

#[derive(Clone, Debug)]
struct Pow {
    neg_one: u32,
    ln_thresholds: [u32; 2],
    ln_scales: [u32; 2],
    ln_offsets: [u32; 2],
    ln_rational: [u32; 2],
    log2e: u32,
    ln2: u32,
    exp_quarter: u32,
    /// Descending polynomial coefficients for `exp_pos`: `[c0, c1, c2, c3]`.
    exp_poly: [u32; 4],
}

/// The table-driven sine and cosine routines and their native wrappers.
#[derive(Clone, Debug)]
pub struct TrigBinding {
    pub sine_native: SourceWindow,
    pub cosine_native: SourceWindow,
    pub sine: SourceWindow,
    pub cosine: SourceWindow,
}

/// Entries of the quarter-wave table: one per index `0..=1024`, so that index `i` and `i + 1`
/// bound each interpolation step.
const TABLE_ENTRIES: usize = 1025;
/// Interpolation fraction bits and table index bits of the fixed-point angle.
const FRACTION_BITS: u32 = 8;
const INDEX_MASK: i32 = 0x3ff;
const QUADRANT_SHIFT: u32 = 18;
const SINGLE_BIAS_SHIFT: u32 = 31 << 23;

/// Angle scale (fixed-point units per radian, as a real) and the quarter-wave table.
#[derive(Clone, Debug)]
struct Trig {
    scale: u32,
    table: Vec<u32>,
}

#[derive(Clone, Debug)]
pub struct ScriptMath {
    zero: u32,
    one: u32,
    /// Reduction threshold, reduction slope and offset, then the rational
    /// numerator/denominator coefficients, in the order the routine reads them.
    reduce: [u32; 3],
    rational: [u32; 3],
    pi_sixth: u32,
    half_pi: u32,
    pi: u32,
    root_bias: u32,
    root_scale: u32,
    odd_mantissa: u32,
    root_steps: u32,
    trig: Option<Trig>,
    pow: Option<Pow>,
}

fn word(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}

fn call(bytes: &[u8], base: u32, at: usize) -> Option<u32> {
    (bytes.get(at) == Some(&0xe8)).then_some(())?;
    Some(
        base.wrapping_add(at as u32 + 5)
            .wrapping_add(word(bytes, at + 1)?),
    )
}

fn negative_nonzero(bits: u32) -> bool {
    bits.wrapping_add(bits) & ((bits as i32 >> 31) as u32) != 0
}

impl ScriptMath {
    pub(crate) fn read(
        image: &[u8],
        binding: &Binding,
        numeric: &NumericPolicy,
        budget: RuleInputBudget,
    ) -> Result<Self, Error> {
        let fail = |problem| Error {
            source_context: numeric.origin().source.clone(),
            problem,
        };
        if binding.image_sha256 != *numeric.image_sha256() || sha256(image) != binding.image_sha256
        {
            return Err(fail(Problem::Identity));
        }
        let pe = Pe::parse(image, budget).map_err(|e| fail(Problem::Image(e)))?;
        let open = |w: &SourceWindow| pe.window(w, true).map_err(|e| fail(Problem::Image(e)));
        let datum = |va: u32| -> Result<u32, Error> {
            let bytes = pe
                .read_from(va, false)
                .map_err(|e| fail(Problem::Image(e)))?;
            let value = word(bytes, 0).ok_or_else(|| fail(Problem::Shape))?;
            real::from_f32(f32::from_bits(value)).map_err(|_| fail(Problem::Shape))
        };
        let shape = |ok: bool| {
            if ok {
                Ok(())
            } else {
                Err(fail(Problem::Shape))
            }
        };
        let initializer = |w: &SourceWindow| {
            numeric
                .integer_initializer(open(w)?, w.va)
                .ok_or_else(|| fail(Problem::Shape))
        };
        let (zero_va, zero) = initializer(&binding.zero_initializer)?;
        let (one_va, one) = initializer(&binding.one_initializer)?;
        let (zero, one) = (zero.to_bits(), one.to_bits());

        let root_native = open(&binding.square_root_native)?;
        let atan2_native = open(&binding.arctangent2_native)?;
        let root = open(&binding.square_root)?;
        let integer_root = open(&binding.integer_root)?;
        let atan2 = open(&binding.arctangent2)?;
        let atan = open(&binding.arctangent)?;
        let threshold_va = numeric.equality_constant_va();
        shape(
            [12, 54, 85]
                .iter()
                .all(|&at| word(root_native, at) == Some(zero_va))
                && word(root_native, 27) == Some(threshold_va)
                && call(root_native, binding.square_root_native.va, 68)
                    == Some(binding.square_root.va)
                && [5, 49, 93]
                    .iter()
                    .all(|&at| word(atan2_native, at) == Some(zero_va))
                && [25, 69]
                    .iter()
                    .all(|&at| word(atan2_native, at) == Some(threshold_va))
                && call(atan2_native, binding.arctangent2_native.va, 111)
                    == Some(binding.arctangent2.va)
                && call(root, binding.square_root.va, 72) == Some(binding.integer_root.va)
                && root.get(0x4d) == Some(&0x2d)
                && root.get(0x54..0x56) == Some(&[0x69, 0xc0][..])
                && root.get(0x6f..0x71) == Some(&[0x81, 0xe1][..])
                && integer_root.get(0x0d..0x0f) == Some(&[0x8d, 0x7e][..])
                && call(atan2, binding.arctangent2.va, 76) == Some(binding.arctangent.va)
                && [32, 115, 233]
                    .iter()
                    .all(|&at| word(atan, at) == Some(one_va)),
        )?;
        let at = |bytes: &[u8], offset| word(bytes, offset).ok_or_else(|| fail(Problem::Shape));
        let half_pi_va = at(atan, 378)?;
        shape(at(atan2, 89)? == half_pi_va)?;
        Ok(Self {
            zero,
            one,
            reduce: [
                datum(at(atan, 72)?)?,
                datum(at(atan, 100)?)?,
                datum(at(atan, 131)?)?,
            ],
            rational: [
                datum(at(atan, 218)?)?,
                datum(at(atan, 253)?)?,
                datum(at(atan, 268)?)?,
            ],
            pi_sixth: datum(at(atan, 348)?)?,
            half_pi: datum(half_pi_va)?,
            pi: datum(at(atan2, 116)?)?,
            root_bias: at(root, 0x4e)?,
            root_scale: at(root, 0x56)?,
            odd_mantissa: at(root, 0x71)?,
            root_steps: u32::from(integer_root[0x0f]),
            trig: binding
                .trig
                .as_ref()
                .map(|trig| Self::read_trig(&pe, trig, numeric.multiplication_va(), &fail))
                .transpose()?,
            pow: binding
                .pow
                .as_ref()
                .map(|pow| Self::read_pow(&pe, pow, numeric, zero_va, one_va, &fail))
                .transpose()?,
        })
    }

    fn read_pow(
        pe: &Pe,
        binding: &PowBinding,
        numeric: &NumericPolicy,
        zero_va: u32,
        one_va: u32,
        fail: &impl Fn(Problem) -> Error,
    ) -> Result<Pow, Error> {
        let open = |w: &SourceWindow| pe.window(w, true).map_err(|e| fail(Problem::Image(e)));
        let shape = |ok: bool| {
            if ok {
                Ok(())
            } else {
                Err(fail(Problem::Shape))
            }
        };
        let datum = |va: u32| -> Result<u32, Error> {
            let bytes = pe
                .read_from(va, false)
                .map_err(|e| fail(Problem::Image(e)))?;
            let value = word(bytes, 0).ok_or_else(|| fail(Problem::Shape))?;
            real::from_f32(f32::from_bits(value)).map_err(|_| fail(Problem::Shape))
        };
        let at = |bytes: &[u8], offset| word(bytes, offset).ok_or_else(|| fail(Problem::Shape));
        let (neg_one_va, neg_one) = numeric
            .integer_initializer(
                open(&binding.neg_one_initializer)?,
                binding.neg_one_initializer.va,
            )
            .ok_or_else(|| fail(Problem::Shape))?;
        let pow_native = open(&binding.pow_native)?;
        let soft_pow = open(&binding.soft_pow)?;
        let int_pow = open(&binding.int_pow)?;
        let soft_ln = open(&binding.soft_ln)?;
        let ln_poly = open(&binding.ln_poly)?;
        let soft_exp = open(&binding.soft_exp)?;
        let exp_pos = open(&binding.exp_pos)?;
        let _truncate = open(&binding.truncate)?;

        let mul_va = numeric.multiplication_va();
        let add_va = numeric.addition_va();
        let sub_va = numeric.subtraction_va();
        let recip_va = numeric.reciprocal_va();
        let lzcnt_va = numeric.leading_zeros_va();
        let threshold_va = numeric.equality_constant_va();

        shape(
            [7, 37, 125, 135]
                .iter()
                .all(|&off| word(pow_native, off) == Some(zero_va))
                && word(pow_native, 107) == Some(one_va)
                && [27, 89]
                    .iter()
                    .all(|&off| word(pow_native, off) == Some(threshold_va))
                && call(pow_native, binding.pow_native.va, 18) == Some(sub_va)
                && call(pow_native, binding.pow_native.va, 63) == Some(sub_va)
                && call(pow_native, binding.pow_native.va, 153) == Some(binding.soft_pow.va)
                && call(soft_pow, binding.soft_pow.va, 0x56) == Some(binding.truncate.va)
                && call(soft_pow, binding.soft_pow.va, 0x63) == Some(binding.int_pow.va)
                && call(soft_pow, binding.soft_pow.va, 0x82) == Some(binding.soft_ln.va)
                && call(soft_pow, binding.soft_pow.va, 0x8d) == Some(mul_va)
                && call(soft_pow, binding.soft_pow.va, 0x97) == Some(binding.soft_exp.va)
                && call(int_pow, binding.int_pow.va, 0x2e) == Some(mul_va)
                && call(int_pow, binding.int_pow.va, 0x43) == Some(mul_va)
                && call(soft_ln, binding.soft_ln.va, 0x3c) == Some(binding.ln_poly.va)
                && call(soft_ln, binding.soft_ln.va, 0x5e) == Some(mul_va)
                && call(soft_ln, binding.soft_ln.va, 0x78) == Some(mul_va)
                && call(soft_ln, binding.soft_ln.va, 0x82) == Some(binding.ln_poly.va)
                && call(soft_ln, binding.soft_ln.va, 0x8f) == Some(add_va)
                && call(soft_ln, binding.soft_ln.va, 0xba) == Some(lzcnt_va)
                && call(soft_ln, binding.soft_ln.va, 0xf6) == Some(mul_va)
                && call(soft_ln, binding.soft_ln.va, 0x104) == Some(add_va)
                && call(soft_ln, binding.soft_ln.va, 0x113) == Some(mul_va)
                && [0x0f, 0x7c, 0xc3]
                    .iter()
                    .all(|&off| word(ln_poly, off) == Some(one_va))
                && word(ln_poly, 0x1b) == Some(neg_one_va)
                && call(ln_poly, binding.ln_poly.va, 0x15) == Some(add_va)
                && call(ln_poly, binding.ln_poly.va, 0x26) == Some(add_va)
                && call(ln_poly, binding.ln_poly.va, 0x3b) == Some(recip_va)
                && call(ln_poly, binding.ln_poly.va, 0x46) == Some(mul_va)
                && call(ln_poly, binding.ln_poly.va, 0x60) == Some(mul_va)
                && call(ln_poly, binding.ln_poly.va, 0x72) == Some(mul_va)
                && call(ln_poly, binding.ln_poly.va, 0x81) == Some(add_va)
                && call(ln_poly, binding.ln_poly.va, 0x8f) == Some(mul_va)
                && call(ln_poly, binding.ln_poly.va, 0xb9) == Some(mul_va)
                && call(ln_poly, binding.ln_poly.va, 0xc8) == Some(add_va)
                && call(ln_poly, binding.ln_poly.va, 0xd9) == Some(recip_va)
                && call(ln_poly, binding.ln_poly.va, 0xe7) == Some(mul_va)
                && call(soft_exp, binding.soft_exp.va, 0x1d) == Some(binding.exp_pos.va)
                && call(soft_exp, binding.soft_exp.va, 0x42) == Some(binding.exp_pos.va)
                && call(soft_exp, binding.soft_exp.va, 0x4c) == Some(recip_va)
                && word(exp_pos, 0x63) == Some(one_va)
                && call(exp_pos, binding.exp_pos.va, 0x58) == Some(sub_va)
                && call(exp_pos, binding.exp_pos.va, 0x161) == Some(binding.int_pow.va)
                && call(exp_pos, binding.exp_pos.va, 0x172) == Some(mul_va),
        )?;

        Ok(Pow {
            neg_one: neg_one.to_bits(),
            ln_thresholds: [datum(at(soft_ln, 0x31)?)?, datum(at(soft_ln, 0x49)?)?],
            ln_scales: [datum(at(soft_ln, 0x55)?)?, datum(at(soft_ln, 0x6f)?)?],
            ln_offsets: [datum(at(soft_ln, 0x50)?)?, datum(at(soft_ln, 0x6a)?)?],
            ln_rational: [datum(at(ln_poly, 0x6d)?)?, datum(at(ln_poly, 0xb4)?)?],
            log2e: datum(at(soft_ln, 0xea)?)?,
            ln2: datum(at(soft_ln, 0x10e)?)?,
            exp_quarter: datum(at(exp_pos, 0x15c)?)?,
            exp_poly: [
                datum(at(exp_pos, 0x86)?)?,
                datum(at(exp_pos, 0x8c)?)?,
                datum(at(exp_pos, 0x92)?)?,
                datum(at(exp_pos, 0x9e)?)?,
            ],
        })
    }

    /// The sine and cosine routines share one shape: scale the angle by a constant through the
    /// shared multiply, truncate to a fixed-point integer, interpolate a quarter-wave table by
    /// quadrant and convert back. Cosine differs from sine by one added quadrant.
    fn read_trig(
        pe: &Pe,
        binding: &TrigBinding,
        multiplication: u32,
        fail: &impl Fn(Problem) -> Error,
    ) -> Result<Trig, Error> {
        let open = |w: &SourceWindow| pe.window(w, true).map_err(|e| fail(Problem::Image(e)));
        let shape = |ok: bool| {
            if ok {
                Ok(())
            } else {
                Err(fail(Problem::Shape))
            }
        };
        let (sine_native, cosine_native) =
            (open(&binding.sine_native)?, open(&binding.cosine_native)?);
        let (sine, cosine) = (open(&binding.sine)?, open(&binding.cosine)?);
        // Offsets of the immediates inside each routine; the cosine routine is one byte longer
        // after its added quadrant, which shifts the table operands by one.
        let operands = |bytes: &[u8], shift: usize| {
            Some([
                word(bytes, 0x88 + shift)?,
                word(bytes, 0x8f + shift)?,
                word(bytes, 0xa4 + shift)?,
                word(bytes, 0xab + shift)?,
            ])
        };
        let (Some([sr0, sr1, sf0, sf1]), Some([cr0, cr1, cf0, cf1])) =
            (operands(sine, 0), operands(cosine, 1))
        else {
            return Err(fail(Problem::Shape));
        };
        let table_va = sf1;
        shape(
            call(sine_native, binding.sine_native.va, 11) == Some(binding.sine.va)
                && call(cosine_native, binding.cosine_native.va, 11) == Some(binding.cosine.va)
                && call(sine, binding.sine.va, 0x13) == Some(multiplication)
                && call(cosine, binding.cosine.va, 0x13) == Some(multiplication)
                && sine.get(7) == Some(&0x68)
                && word(sine, 8) == word(cosine, 8)
                && [sr0, sr1, sf0, sf1] == [cr0, cr1, cf0, cf1]
                && sr0 == table_va.wrapping_add(4 * (TABLE_ENTRIES as u32 - 1))
                && sr1 == sr0.wrapping_sub(4)
                && sf0 == table_va.wrapping_add(4),
        )?;
        let words = |va: u32, count: usize| -> Result<Vec<u32>, Error> {
            let bytes = pe
                .read_from(va, false)
                .map_err(|e| fail(Problem::Image(e)))?;
            (0..count)
                .map(|i| word(bytes, 4 * i).ok_or_else(|| fail(Problem::Shape)))
                .collect()
        };
        let scale = words(word(sine, 8).ok_or_else(|| fail(Problem::Shape))?, 1)?[0];
        real::from_f32(f32::from_bits(scale)).map_err(|_| fail(Problem::Shape))?;
        Ok(Trig {
            scale,
            table: words(table_va, TABLE_ENTRIES)?,
        })
    }

    fn integer_root(&self, mut value: u32) -> u32 {
        let (mut remainder, mut root) = (0u32, 0u32);
        for _ in 0..self.root_steps {
            remainder = (remainder << 2) | (value >> 30);
            value <<= 2;
            root = root.wrapping_add(root);
            if root < remainder {
                remainder = remainder.wrapping_sub(root).wrapping_sub(1);
                root = root.wrapping_add(2);
            }
        }
        root >> 1
    }

    pub(crate) fn square_root(&self, x: u32) -> Result<u32, MathError> {
        if x.wrapping_add(x) & !((x as i32 >> 31) as u32) == 0 {
            return Ok(0);
        }
        let exponent = ((x >> 23) & 0xff) as i32 - 127;
        let mantissa = x & 0x7f_ffff;
        let root = self.integer_root(((mantissa | 0xff80_0000) << 8) | (mantissa >> 15));
        let factor = (root
            .wrapping_sub(self.root_bias)
            .wrapping_mul(self.root_scale)
            >> 8)
            | 127 << 23;
        let odd = ((exponent as u32) << 31) as i32 >> 31;
        let half = (odd + exponent) / 2;
        let scale = (((half + 127) as u32) << 23) | (odd as u32 & self.odd_mantissa);
        real::mul(scale, factor)
    }

    fn arctangent(&self, numeric: &NumericPolicy, a: u32) -> Result<u32, MathError> {
        let [threshold, slope, offset] = self.reduce;
        let [c_denominator, c_numerator, c_linear] = self.rational;
        let mut t = real::abs(a);
        let inverted = f32::from_bits(t) > f32::from_bits(self.one);
        if inverted {
            t = numeric.reciprocal(t);
        }
        let shifted = f32::from_bits(t) > f32::from_bits(threshold);
        if shifted {
            let denominator = real::add(self.one, real::mul(slope, t)?)?;
            t = numeric.division(real::add(t, offset)?, denominator)?;
        }
        let square = real::mul(t, t)?;
        let denominator = real::add(self.one, real::mul(c_denominator, square)?)?;
        let numerator = real::mul(t, real::add(c_linear, real::mul(c_numerator, square)?)?)?;
        let mut result = numeric.division(numerator, denominator)?;
        if shifted {
            result = real::add(result, self.pi_sixth)?;
        }
        if inverted {
            result = real::sub(self.half_pi, result)?;
        }
        Ok(if negative_nonzero(a) {
            result ^ SIGN
        } else {
            result
        })
    }

    fn arctangent2(&self, numeric: &NumericPolicy, y: u32, x: u32) -> Result<u32, MathError> {
        let mut result = if x & 0x7f80_0000 == 0 {
            self.half_pi
        } else {
            self.arctangent(numeric, real::abs(numeric.division(y, x)?))?
        };
        if negative_nonzero(x) {
            result = real::sub(self.pi, result)?;
        }
        Ok(if negative_nonzero(y) {
            result ^ SIGN
        } else {
            result
        })
    }

    fn near_zero(&self, numeric: &NumericPolicy, value: u32) -> Result<bool, MathError> {
        let difference = real::abs(real::sub(value, self.zero)?);
        Ok(numeric.equality_threshold() > f32::from_bits(difference))
    }

    /// The native `Sin`: the table routine with no input filtering.
    pub fn sine_native(&self, x: f32) -> Result<f32, MathError> {
        self.trig(x, 0)
    }

    /// The native `Cos`: the sine routine one quadrant on.
    pub fn cosine_native(&self, x: f32) -> Result<f32, MathError> {
        self.trig(x, 1)
    }

    fn trig(&self, x: f32, quadrant_offset: i32) -> Result<f32, MathError> {
        let trig = self.trig.as_ref().ok_or(MathError::Unsupported)?;
        let angle = real::mul(real::from_f32(x)?, trig.scale)?;
        Ok(f32::from_bits(table_trig(
            &trig.table,
            angle,
            quadrant_offset,
        )))
    }

    /// The native `Pow`: matches the reviewed client's near-zero guards and software routine.
    /// In particular, non-zero base to near-zero power returns `one`, near-zero base to negative
    /// power returns `zero`, and `soft_ln` strips the sign bit of the base on non-integer powers.
    pub fn pow_native(
        &self,
        numeric: &NumericPolicy,
        x: f32,
        power: f32,
    ) -> Result<f32, MathError> {
        let pow = self.pow.as_ref().ok_or(MathError::Unsupported)?;
        let (x, power) = (real::from_f32(x)?, real::from_f32(power)?);
        let x_zero = self.near_zero(numeric, x)?;
        let p_zero = self.near_zero(numeric, power)?;
        if !x_zero && p_zero {
            return Ok(f32::from_bits(self.one));
        }
        if x_zero && f32::from_bits(self.zero) > f32::from_bits(power) {
            return Ok(f32::from_bits(self.zero));
        }
        self.soft_pow(numeric, pow, x, power).map(f32::from_bits)
    }

    fn soft_pow(
        &self,
        numeric: &NumericPolicy,
        pow: &Pow,
        x: u32,
        power: u32,
    ) -> Result<u32, MathError> {
        let truncated = truncate_real(power);
        if f32::from_bits(truncated) == f32::from_bits(power) && !negative_nonzero(power) {
            return int_pow(x, truncate_i32(power));
        }
        if x & 0x7f80_0000 == 0 {
            return Ok(0);
        }
        let log_x = self.soft_ln(numeric, pow, x)?;
        let scaled = real::mul(power, log_x)?;
        self.soft_exp(numeric, pow, scaled)
    }

    fn soft_ln(&self, numeric: &NumericPolicy, pow: &Pow, x: u32) -> Result<u32, MathError> {
        // Matches `0x9a196a..0x9a1980`: the mantissa is rebiased without reading the sign bit.
        let mantissa = (x & 0x7f_ffff) | 0x3f80_0000;
        let exponent = ((x >> 23) & 0xff) as i32 - 127;
        let frac = if f32::from_bits(mantissa) >= f32::from_bits(pow.ln_thresholds[0]) {
            self.ln_poly(numeric, pow, mantissa)?
        } else if f32::from_bits(mantissa) >= f32::from_bits(pow.ln_thresholds[1]) {
            let scaled = real::mul(mantissa, pow.ln_scales[0])?;
            real::add(pow.ln_offsets[0], self.ln_poly(numeric, pow, scaled)?)?
        } else {
            let scaled = real::mul(mantissa, pow.ln_scales[1])?;
            real::add(pow.ln_offsets[1], self.ln_poly(numeric, pow, scaled)?)?
        };
        let exp_real = real::from_i32(exponent)?;
        real::mul(pow.ln2, real::add(exp_real, real::mul(frac, pow.log2e)?)?)
    }

    fn ln_poly(&self, numeric: &NumericPolicy, pow: &Pow, x: u32) -> Result<u32, MathError> {
        let den0 = real::add(x, self.one)?;
        let num0 = real::add(x, pow.neg_one)?;
        let t = if num0 == den0 {
            0x3f80_0000
        } else {
            real::mul(num0, numeric.reciprocal(den0))?
        };
        let t2 = real::mul(t, t)?;
        let mut num = real::mul(t, real::add(self.one, real::mul(t2, pow.ln_rational[0])?)?)?;
        if num & 0x7f80_0000 != 0 {
            num = num.wrapping_add(0x0080_0000);
        }
        let den = real::add(self.one, real::mul(t2, pow.ln_rational[1])?)?;
        if num == den {
            Ok(num)
        } else {
            real::mul(num, numeric.reciprocal(den))
        }
    }

    fn soft_exp(&self, numeric: &NumericPolicy, pow: &Pow, x: u32) -> Result<u32, MathError> {
        if negative_nonzero(x) {
            Ok(numeric.reciprocal(self.exp_pos(pow, x ^ SIGN)?))
        } else {
            self.exp_pos(pow, x)
        }
    }

    fn exp_pos(&self, pow: &Pow, x: u32) -> Result<u32, MathError> {
        let x4 = if x & 0x7f80_0000 != 0 {
            x.wrapping_add(0x0100_0000)
        } else {
            x
        };
        let int_part = truncate_real(x4);
        let diff = real::sub(x4, int_part)?;
        let frac = if (diff.wrapping_sub(0x0180_0000) ^ diff) as i32 >= 0 {
            diff.wrapping_add(0xff00_0000)
        } else {
            0
        };
        let [c0, c1, c2, c3] = pow.exp_poly;
        let mut acc = real::add(c2, real::mul(frac, c3)?)?;
        acc = real::add(c1, real::mul(frac, acc)?)?;
        acc = real::add(c0, real::mul(frac, acc)?)?;
        acc = real::add(self.one, real::mul(frac, acc)?)?;
        acc = real::add(self.one, real::mul(frac, acc)?)?;
        let base_pow = int_pow(pow.exp_quarter, truncate_i32(x4))?;
        real::mul(acc, base_pow)
    }

    /// The native wrapper: near-zero or negative input yields the zero constant.
    pub fn square_root_native(&self, numeric: &NumericPolicy, x: f32) -> Result<f32, MathError> {
        let x = real::from_f32(x)?;
        if self.near_zero(numeric, x)? || f32::from_bits(self.zero) > f32::from_bits(x) {
            return Ok(f32::from_bits(self.zero));
        }
        self.square_root(x).map(f32::from_bits)
    }

    /// The native wrapper: both coordinates near zero yield the zero constant.
    pub fn arctangent2_native(
        &self,
        numeric: &NumericPolicy,
        y: f32,
        x: f32,
    ) -> Result<f32, MathError> {
        let (y, x) = (real::from_f32(y)?, real::from_f32(x)?);
        if self.near_zero(numeric, x)? && self.near_zero(numeric, y)? {
            return Ok(f32::from_bits(self.zero));
        }
        self.arctangent2(numeric, y, x).map(f32::from_bits)
    }
}

/// Truncate a binary32 float toward zero without converting to an integer (`0x9a1bea..0x9a1c1b`).
fn truncate_real(bits: u32) -> u32 {
    let exponent = ((bits >> 23) & 0xff) as i32 - 127;
    if exponent < 0 {
        0
    } else if exponent < 23 {
        bits & ((i32::MIN >> (exponent + 8)) as u32)
    } else {
        bits
    }
}

/// Truncate a binary32 float to `i32` with x86 masked shifts (`0x9a07b0`).
fn truncate_i32(bits: u32) -> i32 {
    let exponent = (bits >> 23) & 0xff;
    if exponent < 0x7f {
        0
    } else {
        let mantissa = (bits & 0x7f_ffff) | 0x80_0000;
        let shift = 0x96 - exponent as i32;
        let magnitude = if shift >= 0 {
            mantissa >> (shift & 31)
        } else {
            mantissa << ((-shift) & 31)
        };
        let sign = (bits as i32) >> 31;
        ((magnitude as i32) ^ sign).wrapping_sub(sign)
    }
}

/// Exponentiation by squaring using the reviewed real multiply (`0x9a1ca0`).
fn int_pow(mut base: u32, mut exp: i32) -> Result<u32, MathError> {
    let mut result = 0x3f80_0000u32;
    while exp != 0 {
        if exp & 1 != 0 {
            result = real::mul(result, base)?;
        }
        base = real::mul(base, base)?;
        exp >>= 1;
    }
    Ok(result)
}

/// Truncate the scaled angle to a fixed-point integer, interpolate the quarter-wave table for
/// its quadrant and rebuild the real, discarding low bits as the routine does.
fn table_trig(table: &[u32], angle: u32, quadrant_offset: i32) -> u32 {
    let exponent = (angle >> 23) & 0xff;
    let units: i32 = if exponent < 0x7f {
        0
    } else {
        let mantissa = (angle & 0x7f_ffff) | 0x80_0000;
        let shift = 0x96 - exponent as i32;
        // x86 shifts mask the count to five bits.
        let magnitude = if shift >= 0 {
            mantissa >> (shift & 31)
        } else {
            mantissa << ((-shift) & 31)
        };
        let sign = (angle as i32) >> 31;
        ((magnitude as i32) ^ sign).wrapping_sub(sign)
    };
    let fraction = (units & 0xff) as u32;
    let replicated = fraction | fraction << 8 | fraction << 16 | fraction << 24;
    let quadrant = ((units >> QUADRANT_SHIFT).wrapping_add(quadrant_offset) & 3) as u32;
    let index = ((units >> FRACTION_BITS) & INDEX_MASK) as usize;
    let high = |difference: u32| ((u64::from(difference) * u64::from(replicated)) >> 32) as u32;
    let value = if quadrant & 1 == 1 {
        let upper = table[TABLE_ENTRIES - 1 - index];
        let lower = table[TABLE_ENTRIES - 2 - index];
        let step = high(upper.wrapping_sub(lower));
        step.wrapping_neg().wrapping_add(upper)
    } else {
        let lower = table[index];
        let step = high(table[index + 1].wrapping_sub(lower));
        step.wrapping_add(lower)
    };
    let negate = -(((quadrant >> 1) & 1) as i32);
    let signed = ((value as i32) ^ negate).wrapping_sub(negate);
    let mut bits = 0u32;
    if signed != 0 {
        let sign = (signed as u32) & SIGN;
        let magnitude = ((signed ^ (signed >> 31)).wrapping_sub(signed >> 31)) as u32;
        let leading = magnitude.leading_zeros();
        let msb = 31 - leading;
        let move_by = leading as i32 - 8;
        let mantissa = if move_by >= 0 {
            magnitude << (move_by & 31)
        } else {
            ((magnitude as i32) >> ((-move_by) & 31)) as u32
        };
        bits = ((msb + 127) << 23) | (mantissa & 0x7f_ffff) | sign;
    }
    if bits & 0x7f80_0000 != 0 {
        bits = bits.wrapping_sub(SINGLE_BIAS_SHIFT);
    }
    bits
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The routine scales the 8-bit interpolation fraction by 1/255 (a replicated byte), so it
    /// reaches the next table entry one step early; the error stays under this bound.
    const TOLERANCE: f64 = 3e-5;

    /// A nonstock quarter-wave table sampled at 1024 steps per quadrant.
    fn table() -> Vec<u32> {
        (0..TABLE_ENTRIES)
            .map(|i| {
                let angle = i as f64 * std::f64::consts::FRAC_PI_2 / 1024.0;
                (angle.sin() * f64::from(i32::MAX)).round() as u32
            })
            .collect()
    }

    fn scale() -> u32 {
        (((1u32 << 20) as f64 / std::f64::consts::TAU) as f32).to_bits()
    }

    fn eval(table: &[u32], x: f32, quadrant_offset: i32) -> f32 {
        let angle = real::mul(real::from_f32(x).unwrap(), scale()).unwrap();
        f32::from_bits(table_trig(table, angle, quadrant_offset))
    }

    #[test]
    fn sine_and_cosine_follow_the_table_across_quadrants() {
        let table = table();
        for step in -40..=40 {
            let x = step as f32 * 0.37;
            let (sin, cos) = (eval(&table, x, 0), eval(&table, x, 1));
            assert!(
                (f64::from(sin) - f64::from(x).sin()).abs() < TOLERANCE,
                "sin {x}: {sin}"
            );
            assert!(
                (f64::from(cos) - f64::from(x).cos()).abs() < TOLERANCE,
                "cos {x}: {cos}"
            );
        }
    }

    #[test]
    fn zero_symmetry_and_huge_angles_hold() {
        let table = table();
        assert_eq!(eval(&table, 0.0, 0), 0.0);
        for x in [0.1f32, 1.0, 2.5, 4.0, 6.0] {
            // Negative angles wrap through the table, so the pair is odd and even only to the
            // routine's own accuracy.
            assert!(f64::from(eval(&table, -x, 0) + eval(&table, x, 0)).abs() < TOLERANCE);
            assert!(f64::from(eval(&table, -x, 1) - eval(&table, x, 1)).abs() < TOLERANCE);
        }
        // Counts above the word size wrap like the routine's shifts and stay finite.
        for x in [1.0e9f32, -1.0e9, 3.0e38] {
            assert!(eval(&table, x, 0).is_finite());
            assert!(eval(&table, x, 1).abs() <= 1.0);
        }
    }

    #[test]
    fn truncate_and_int_pow_match_reviewed_semantics() {
        assert_eq!(f32::from_bits(truncate_real(0.99_f32.to_bits())), 0.0);
        assert_eq!(f32::from_bits(truncate_real(3.75_f32.to_bits())), 3.0);
        assert_eq!(f32::from_bits(truncate_real((-3.75_f32).to_bits())), -3.0);
        assert_eq!(truncate_i32(0.99_f32.to_bits()), 0);
        assert_eq!(truncate_i32(3.75_f32.to_bits()), 3);
        assert_eq!(truncate_i32((-3.75_f32).to_bits()), -3);
        assert_eq!(f32::from_bits(int_pow(2.0_f32.to_bits(), 0).unwrap()), 1.0);
        assert_eq!(f32::from_bits(int_pow(0.0_f32.to_bits(), 0).unwrap()), 1.0);
        assert_eq!(
            f32::from_bits(int_pow((-2.0_f32).to_bits(), 3).unwrap()),
            -8.0
        );
        assert_eq!(
            f32::from_bits(int_pow(2.0_f32.to_bits(), 10).unwrap()),
            1024.0
        );
    }

    #[test]
    fn pow_exp_pos_matches_synthetic_taylor_coefficients() {
        // Synthetic Taylor coefficients (1/2!, 1/3!, 1/4!, 1/5!), not copied from the image.
        let pow = Pow {
            neg_one: (-1.0_f32).to_bits(),
            ln_thresholds: [0.875_f32.to_bits(), 0.656_25_f32.to_bits()],
            ln_scales: [2.0_f32.powf(0.4).to_bits(), 2.0_f32.powf(0.8).to_bits()],
            ln_offsets: [
                (-0.4 * std::f32::consts::LN_2).to_bits(),
                (-0.8 * std::f32::consts::LN_2).to_bits(),
            ],
            ln_rational: [(-0.25_f32).to_bits(), (-0.6_f32).to_bits()],
            log2e: std::f32::consts::LOG2_E.to_bits(),
            ln2: std::f32::consts::LN_2.to_bits(),
            exp_quarter: 0.25_f32.exp().to_bits(),
            exp_poly: [
                (1.0_f32 / 2.0).to_bits(),
                (1.0_f32 / 6.0).to_bits(),
                (1.0_f32 / 24.0).to_bits(),
                (1.0_f32 / 120.0).to_bits(),
            ],
        };
        let math = ScriptMath {
            zero: 0.0_f32.to_bits(),
            one: 1.0_f32.to_bits(),
            reduce: [0; 3],
            rational: [0; 3],
            pi_sixth: 0,
            half_pi: 0,
            pi: 0,
            root_bias: 0,
            root_scale: 0,
            odd_mantissa: 0,
            root_steps: 0,
            trig: None,
            pow: Some(pow.clone()),
        };
        for x in [0.0_f32, 0.25, 0.5, 1.0, 2.5, 4.0] {
            let got = f32::from_bits(math.exp_pos(&pow, x.to_bits()).unwrap());
            let want = x.exp();
            assert!(
                (got - want).abs() / want < 1e-4,
                "exp({x}): {got} vs {want}"
            );
        }
    }
}

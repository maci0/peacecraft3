//! The selected range enumerator and `IsUnitInRange*` normalized distance tests.
use crate::{neutral_rule_input::Pe, script_random::real};

#[derive(Clone, Debug)]
pub(crate) struct Rules {
    minimum: u32,
    adjustment: u32,
    inclusive: bool,
    minimum_radius: f32,
    /// Minimum normalized radius floor (`0x10db0a4` = `0.49f` in 1.29.2.9231) applied by `0x7ff5d0`
    /// (`IsUnitInRange`) to `d/scale + col_a/scale + col_b/scale` before squaring.
    unit_range_min_radius: f32,
    /// Squared normalized-distance equality tolerance (`0x10db054` = `0.001f` in 1.29.2.9231)
    /// applied by both `0x7ff460` (`IsUnitInRangeXY`/`Loc`) and `0x7ff5d0` (`IsUnitInRange`).
    unit_range_tolerance: f32,
}

/// Opcode/operand widths of the bounded instruction grammar decoded by [`Rules::read`]:
/// - group range (`0x807af7..0x807d84`): 7 + 4 + 3*(6+5) + 2*5 + 6 = 60 bytes
/// - `IsUnitInRangeXY`/`Loc` (`0x7ff493..0x7ff59e`): (6+5) + 4*5 + 8 + 4 = 43 bytes
/// - `IsUnitInRange` (`0x7ff62f..0x7ff728`): (6+5) + 6 + 7 + 4 + 5*5 + 8 = 61 bytes
pub(super) const INPUT_BYTES: usize = 60 + 43 + 61;

impl Rules {
    pub(super) fn exponent(&self) -> i32 {
        ((self.adjustment as i32).unsigned_abs() / (1 << 23)) as i32
    }
    pub(super) fn read(pe: &Pe<'_>, budget: usize) -> Result<Self, String> {
        // Opcode/operand widths of the bounded instruction grammar below.
        if budget < INPUT_BYTES {
            return Err("group range source budget exceeded".into());
        }
        Self::decode(|va, len, code| {
            if !code && pe.zero_filled(va, len as u32) {
                return Ok(vec![0; len]);
            }
            pe.read_from(va, code)
                .map_err(|e| e.to_string())?
                .get(..len)
                .map(<[u8]>::to_vec)
                .ok_or_else(|| format!("group range truncated at {va:#x}"))
        })
    }

    fn decode(read: impl Fn(u32, usize, bool) -> Result<Vec<u8>, String>) -> Result<Self, String> {
        let operand = |va, opcode: &[u8]| {
            let code = read(va, opcode.len() + 4, true)?;
            if !code.starts_with(opcode) || code.len() != opcode.len() + 4 {
                return Err(format!("group range instruction changed at {va:#x}"));
            }
            Ok(u32::from_le_bytes(code[opcode.len()..].try_into().unwrap()))
        };
        let scalar = |va, label| -> Result<f32, String> {
            let value = f32::from_bits(u32::from_le_bytes(
                read(va, 4, false)?
                    .try_into()
                    .map_err(|_| format!("{label} truncated"))?,
            ));
            if !value.is_finite() {
                return Err(format!("{label} unsupported"));
            }
            Ok(value)
        };
        let call = |va: u32, target: u32| -> Result<(), String> {
            let displacement = operand(va, &[0xe8])?;
            if va.wrapping_add(5).wrapping_add(displacement) != target {
                return Err(format!("group range numeric call changed at {va:#x}"));
            }
            Ok(())
        };
        let minimum_radius_va = operand(0x807af7, &[0x0f, 0x2f, 0x05])?;
        let minimum_radius = scalar(minimum_radius_va, "group range radius threshold")?;
        let minimum = operand(0x807b2e, &[0x8d, 0x88])?;
        let adjustment = operand(0x807b36, &[0x05])?;
        for (min_va, scale_va) in [
            (0x807b58, 0x807b60),
            (0x807b87, 0x807b8f),
            // IsUnitInRangeXY/Loc (0x7ff460) and IsUnitInRange (0x7ff5d0) distance normalizers.
            (0x7ff493, 0x7ff49b),
            (0x7ff62f, 0x7ff637),
        ] {
            if operand(min_va, &[0x8d, 0x88])? != minimum
                || operand(scale_va, &[0x05])? != adjustment
            {
                return Err("group range coordinate/radius scales differ".into());
            }
        }
        for (va, target) in [
            (0x807d3c_u32, 0x99ffe0),
            (0x807d71, 0x9a1110),
            // 0x7ff460 (IsUnitInRangeXY / IsUnitInRangeLoc): add, mul, dist_sq, sub.
            (0x7ff4bf, 0x9a01c0),
            (0x7ff4d2, 0x99ffe0),
            (0x7ff56c, 0x9a1110),
            (0x7ff591, 0x9a00b0),
            // 0x7ff5d0 (IsUnitInRange): add, add, mul, dist_sq, sub.
            (0x7ff65b, 0x9a01c0),
            (0x7ff67a, 0x9a01c0),
            (0x7ff6a5, 0x99ffe0),
            (0x7ff6f6, 0x9a1110),
            (0x7ff71b, 0x9a00b0),
        ] {
            call(va, target)?;
        }
        let edge = read(0x807d7e, 6, true)?;
        let inclusive = match edge.as_slice() {
            [0x0f, 0x2f, 0x45, 0xec, 0x77, _] => true,
            [0x0f, 0x2f, 0x45, 0xec, 0x73, _] => false,
            _ => return Err("group range distance comparison changed".into()),
        };
        let min_radius_va = operand(0x7ff67f, &[0x8b, 0x0d])?;
        if operand(0x7ff68f, &[0x0f, 0x2f, 0x05])? != min_radius_va {
            return Err("unit range minimum radius operands differ".into());
        }
        let unit_range_min_radius = scalar(min_radius_va, "unit range minimum radius")?;
        let tol_va = operand(0x7ff596, &[0xf3, 0x0f, 0x10, 0x05])?;
        if operand(0x7ff720, &[0xf3, 0x0f, 0x10, 0x05])? != tol_va {
            return Err("unit range tolerance operands differ".into());
        }
        let unit_range_tolerance = scalar(tol_va, "unit range tolerance")?;
        if unit_range_min_radius < 0.0 || unit_range_tolerance < 0.0 {
            return Err("unit range scalar negative".into());
        }
        if minimum as i32 >= 0
            || adjustment as i32 >= 0
            || adjustment % (1 << 23) != 0
            || minimum % (1 << 23) != 0
        {
            return Err("group range normalization exponent unsupported".into());
        }
        Ok(Self {
            minimum,
            adjustment,
            inclusive,
            minimum_radius,
            unit_range_min_radius,
            unit_range_tolerance,
        })
    }

    fn normalized(&self, value: u32) -> Result<u32, real::MathError> {
        let mask = !(((value.wrapping_add(self.minimum) ^ value) as i32 >> 31) as u32);
        let bits = mask & value.wrapping_add(self.adjustment);
        real::from_f32(f32::from_bits(bits))
    }

    fn normalized_point(
        &self,
        point: [f32; 2],
        origin: [f32; 2],
    ) -> Result<[u32; 2], real::MathError> {
        let mut out = [0; 2];
        for axis in 0..2 {
            out[axis] = self.normalized(real::sub(
                real::from_f32(point[axis])?,
                real::from_f32(origin[axis])?,
            )?)?;
        }
        Ok(out)
    }

    fn normalized_distance_squared(
        &self,
        a: [f32; 2],
        b: [f32; 2],
        origin: [f32; 2],
    ) -> Result<u32, real::MathError> {
        let pa = self.normalized_point(a, origin)?;
        let pb = self.normalized_point(b, origin)?;
        // 0x9a1110 returns 0 immediately when both normalized coordinates match bit-for-bit.
        if pa == pb {
            return Ok(0);
        }
        let dx = real::sub(pb[0], pa[0])?;
        let dy = real::sub(pb[1], pa[1])?;
        real::add(real::mul(dx, dx)?, real::mul(dy, dy)?)
    }

    fn within_unit_range_tolerance(
        &self,
        radius_sq: u32,
        dist_sq: u32,
    ) -> Result<bool, real::MathError> {
        if f32::from_bits(radius_sq) > f32::from_bits(dist_sq) {
            return Ok(true);
        }
        let diff = real::abs(real::sub(dist_sq, radius_sq)?);
        Ok(f32::from_bits(diff) < self.unit_range_tolerance)
    }

    /// Native `0x7ff5d0` (`IsUnitInRange`): scales `distance`, `col_a`, `col_b` into normalized
    /// grid coordinates, clamps `sum` to `max(sum, unit_range_min_radius)`, squares, and compares
    /// against normalized squared distance with `unit_range_tolerance`.
    pub(crate) fn unit_in_range_unit(
        &self,
        pos_a: [f32; 2],
        col_a: f32,
        pos_b: [f32; 2],
        col_b: f32,
        distance: f32,
        origin: [f32; 2],
    ) -> Result<bool, String> {
        let eval = || {
            let d = self.normalized(real::from_f32(distance)?)?;
            let ca = self.normalized(real::from_f32(col_a)?)?;
            let cb = self.normalized(real::from_f32(col_b)?)?;
            // 0x7ff65b adds other's collision first, then 0x7ff67a adds self's collision.
            let sum = real::add(real::add(d, cb)?, ca)?;
            let radius = if f32::from_bits(sum) > self.unit_range_min_radius {
                sum
            } else {
                real::from_f32(self.unit_range_min_radius)?
            };
            let radius_sq = real::mul(radius, radius)?;
            let dist_sq = self.normalized_distance_squared(pos_b, pos_a, origin)?;
            self.within_unit_range_tolerance(radius_sq, dist_sq)
        };
        eval().map_err(|e| format!("unit range query: {e}"))
    }

    /// Native `0x7ff460` (`IsUnitInRangeXY` / `IsUnitInRangeLoc`): scales `distance` and `col_a`
    /// into normalized grid coordinates, squares their sum directly (without the `0x7ff5d0`
    /// minimum-radius floor), and compares against normalized squared distance with
    /// `unit_range_tolerance`.
    pub(crate) fn unit_in_range_point(
        &self,
        pos_a: [f32; 2],
        col_a: f32,
        point: [f32; 2],
        distance: f32,
        origin: [f32; 2],
    ) -> Result<bool, String> {
        let eval = || {
            let d = self.normalized(real::from_f32(distance)?)?;
            let ca = self.normalized(real::from_f32(col_a)?)?;
            let radius = real::add(d, ca)?;
            let radius_sq = real::mul(radius, radius)?;
            let dist_sq = self.normalized_distance_squared(point, pos_a, origin)?;
            self.within_unit_range_tolerance(radius_sq, dist_sq)
        };
        eval().map_err(|e| format!("unit point range query: {e}"))
    }

    pub(crate) fn prepare(
        &self,
        center: [f32; 2],
        radius: f32,
        origin: [f32; 2],
    ) -> Result<Query<'_>, String> {
        let prepare = || {
            if radius < self.minimum_radius {
                return Err(real::MathError::Unsupported);
            }
            let radius = self.normalized(real::from_f32(radius)?)?;
            let mut point = [0; 2];
            for axis in 0..2 {
                point[axis] = self.normalized(real::sub(
                    real::from_f32(center[axis])?,
                    real::from_f32(origin[axis])?,
                )?)?;
            }
            Ok(Query {
                rules: self,
                center: point,
                squared: real::mul(radius, radius)?,
                origin,
            })
        };
        prepare().map_err(|e| format!("group range geometry: {e}"))
    }
}

pub(crate) struct Query<'a> {
    rules: &'a Rules,
    center: [u32; 2],
    squared: u32,
    origin: [f32; 2],
}

impl Query<'_> {
    /// Software-real bits in the selected image's normalized coordinate space.
    pub(crate) fn distance_squared(&self, point: [f32; 2]) -> Result<u32, String> {
        let distance = || {
            let mut squared = [0; 2];
            for axis in 0..2 {
                let point = self.rules.normalized(real::sub(
                    real::from_f32(point[axis])?,
                    real::from_f32(self.origin[axis])?,
                )?)?;
                let delta = real::sub(self.center[axis], point)?;
                squared[axis] = real::mul(delta, delta)?;
            }
            real::add(squared[0], squared[1])
        };
        distance().map_err(|e| format!("group range distance: {e}"))
    }

    pub(crate) fn contains(&self, point: [f32; 2]) -> Result<bool, String> {
        let distance = self.distance_squared(point)?;
        Ok(if self.rules.inclusive {
            real::below_or_equal(distance, self.squared)
        } else {
            f32::from_bits(distance) < f32::from_bits(self.squared)
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    pub(crate) fn rules(exponent: u32) -> Rules {
        decode_fixture(exponent, true, 0., 0.375, 0.0005).unwrap()
    }
    fn decode_fixture(
        exponent: u32,
        inclusive: bool,
        minimum_radius: f32,
        unit_range_min_radius: f32,
        unit_range_tolerance: f32,
    ) -> Result<Rules, String> {
        Rules::decode(|va, _, code| {
            let (opcode, value): (&[u8], u32) = match (va, code) {
                (0x807af7, true) => (&[0x0f, 0x2f, 0x05], 0x300200),
                (0x300200, false) => return Ok(minimum_radius.to_le_bytes().to_vec()),
                (0x7ff67f, true) => (&[0x8b, 0x0d], 0x300204),
                (0x7ff68f, true) => (&[0x0f, 0x2f, 0x05], 0x300204),
                (0x300204, false) => return Ok(unit_range_min_radius.to_le_bytes().to_vec()),
                (0x7ff596 | 0x7ff720, true) => (&[0xf3, 0x0f, 0x10, 0x05], 0x300208),
                (0x300208, false) => return Ok(unit_range_tolerance.to_le_bytes().to_vec()),
                (0x807b2e | 0x807b58 | 0x807b87 | 0x7ff493 | 0x7ff62f, true) => {
                    (&[0x8d, 0x88], 0u32.wrapping_sub((exponent + 1) << 23))
                }
                (0x807b36 | 0x807b60 | 0x807b8f | 0x7ff49b | 0x7ff637, true) => {
                    (&[0x05], 0u32.wrapping_sub(exponent << 23))
                }
                (0x7ff4bf | 0x7ff65b | 0x7ff67a, true) => {
                    (&[0xe8], 0x9a01c0u32.wrapping_sub(va + 5))
                }
                (0x807d3c | 0x7ff4d2 | 0x7ff6a5, true) => {
                    (&[0xe8], 0x99ffe0u32.wrapping_sub(va + 5))
                }
                (0x807d71 | 0x7ff56c | 0x7ff6f6, true) => {
                    (&[0xe8], 0x9a1110u32.wrapping_sub(va + 5))
                }
                (0x7ff591 | 0x7ff71b, true) => (&[0xe8], 0x9a00b0u32.wrapping_sub(va + 5)),
                (0x807d7e, true) => {
                    return Ok(vec![
                        0x0f,
                        0x2f,
                        0x45,
                        0xec,
                        if inclusive { 0x77 } else { 0x73 },
                        0x1e,
                    ]);
                }
                _ => return Err("unprovided fixture instruction".into()),
            };
            Ok([opcode, &value.to_le_bytes()].concat())
        })
    }
    #[test]
    fn nonstock_range_operands_preserve_edges_origin_and_numeric_refusals() {
        for exponent in [2, 4, 7] {
            for inclusive in [false, true] {
                let rules = decode_fixture(exponent, inclusive, 0., 0.375, 0.0005).unwrap();
                let query = rules.prepare([35., -12.], 13., [19., -28.]).unwrap();
                assert_eq!(query.contains([40., 0.]).unwrap(), inclusive);
                assert!(query.contains([35., -12.]).unwrap());
                assert!(!query.contains([48.25, -12.]).unwrap());
                for radius in [-1., f32::NAN, f32::INFINITY] {
                    assert!(rules.prepare([0.; 2], radius, [0.; 2]).is_err());
                }
            }
        }
        assert!(decode_fixture(0, true, 0., 0.375, 0.0005).is_err());
        let threshold = decode_fixture(3, true, 7., 0.375, 0.0005).unwrap();
        assert!(threshold.prepare([0.; 2], 6., [0.; 2]).is_err());
        assert!(threshold.prepare([0.; 2], 8., [0.; 2]).is_ok());
        assert!(decode_fixture(3, true, 0., -0.25, 0.0005).is_err());
        assert!(decode_fixture(3, true, 0., 0.375, -0.001).is_err());
        assert!(decode_fixture(3, true, 0., f32::NAN, 0.0005).is_err());
        assert!(decode_fixture(3, true, 0., 0.375, f32::INFINITY).is_err());
        assert!(Rules::decode(|_, n, _| Ok(vec![0; n])).is_err());
        assert!(Rules::decode(|_, _, _| Ok(Vec::new())).is_err());
    }

    #[test]
    fn unit_in_range_decodes_nonstock_floor_and_tolerance_and_preserves_point_asymmetry() {
        // exponent=2 -> scale=4 world units per normalized unit.
        // min_radius=1.5 normalized -> 6.0 world units floor on unit-to-unit only.
        // tolerance=0.25 normalized^2.
        let rules = decode_fixture(2, true, 0., 1.5, 0.25).unwrap();
        // Unit-to-unit clamps negative/small sum to 1.5 normalized (6.0 world units).
        assert!(
            rules
                .unit_in_range_unit([0., 0.], 0., [6., 0.], 0., -100., [0., 0.])
                .unwrap()
        );
        // Normalized dist_sq = (6.25/4)^2 = 2.44140625, r_sq = 1.5^2 = 2.25, diff = 0.1914 < 0.25 -> true.
        assert!(
            rules
                .unit_in_range_unit([0., 0.], 0., [6.25, 0.], 0., -100., [0., 0.])
                .unwrap()
        );
        // Normalized dist_sq = (6.5/4)^2 = 2.640625, r_sq = 2.25, diff = 0.3906 >= 0.25 -> false.
        assert!(
            !rules
                .unit_in_range_unit([0., 0.], 0., [6.5, 0.], 0., -100., [0., 0.])
                .unwrap()
        );
        // Unit-to-point (0x7ff460) does NOT apply unit_range_min_radius:
        // d=0, col=0 -> radius=0, r_sq=0; dist=4.0 -> norm_dist_sq=1.0 >= 0.25 -> false.
        assert!(
            !rules
                .unit_in_range_point([0., 0.], 0., [4., 0.], 0., [0., 0.])
                .unwrap()
        );
        // Negative d on unit-to-point squares (d + col)/scale directly (0x7ff4bf..0x7ff4d2):
        // d=-12, col=0 -> norm_r=-3.0, r_sq=9.0; dist=12.0 -> norm_dist_sq=9.0 -> true.
        assert!(
            rules
                .unit_in_range_point([0., 0.], 0., [12., 0.], -12., [0., 0.])
                .unwrap()
        );
    }

    #[test]
    fn normalized_distance_matches_membership_with_nonstock_exponents_and_origins() {
        for exponent in [2, 4, 7] {
            let rules = decode_fixture(exponent, true, 0., 0.375, 0.0005).unwrap();
            let center = [35., -12.];
            let query = rules.prepare(center, 13., [19., -28.]).unwrap();
            let edge = query.distance_squared([40., 0.]).unwrap();
            assert_eq!(edge, query.squared);
            assert_eq!(query.distance_squared(center).unwrap(), 0);
            assert!(query.distance_squared([40., -1.]).unwrap() < edge);
            assert!(query.distance_squared([40., 1.]).unwrap() > edge);
            for point in [[40., -1.], [40., 0.], [40., 1.], center] {
                assert_eq!(
                    query.contains(point).unwrap(),
                    real::below_or_equal(query.distance_squared(point).unwrap(), query.squared)
                );
            }
            for point in [[f32::NAN, 0.], [0., f32::INFINITY]] {
                assert!(query.distance_squared(point).is_err());
                assert!(query.contains(point).is_err());
            }
            let zero = rules.prepare([-0., 0.], 0., [0.; 2]).unwrap();
            assert_eq!(zero.distance_squared([0., -0.]).unwrap(), 0);
        }
    }

    #[test]
    #[ignore = "requires PC3_RANGE_IMAGE pointing to the selected local Legacy executable"]
    fn supplied_group_range_image_decodes_the_selected_inclusive_center_test() {
        use std::io::Read;
        const IMAGE_BUDGET: usize = 32 << 20;
        let path = std::env::var("PC3_RANGE_IMAGE").expect("PC3_RANGE_IMAGE required");
        let mut image = Vec::new();
        std::fs::File::open(path)
            .unwrap()
            .take(IMAGE_BUDGET as u64 + 1)
            .read_to_end(&mut image)
            .unwrap();
        assert!(
            image.len() <= IMAGE_BUDGET,
            "selected image exceeds test budget"
        );
        assert_eq!(
            crate::neutral_player::sha256(&image),
            crate::menu_lighting::REVIEWED_IMAGE
        );
        let pe = Pe::parse(
            &image,
            crate::neutral_player::RuleInputBudget {
                image_bytes: IMAGE_BUDGET,
                profile_bytes: 4096,
                sections: 96,
            },
        )
        .unwrap();
        assert!(Rules::read(&pe, 0).is_err());
        let count_rules = crate::unit_placement::group_count::Rules::read(&pe, 4096).unwrap();
        assert!(crate::unit_placement::group_count::Rules::read(&pe, 0).is_err());
        let mut count = count_rules.cursor(Some(2));
        assert!(!count.full());
        count.insert();
        assert!(!count.full());
        count.insert();
        assert!(count.full());
        for limit in [0, -1, i32::MIN] {
            assert!(!count_rules.cursor(Some(limit)).full());
        }
        let rules = Rules::read(&pe, 4096).unwrap();
        let query = rules.prepare([16., 16.], 32., [0., 0.]).unwrap();
        assert!(query.contains([48., 16.]).unwrap());
        assert!(!query.contains([48.25, 16.]).unwrap());
        // Native 0x7ff5d0 floor (0.49 * 32 = 15.68 world units) vs 0x7ff460 (no floor).
        assert!(
            rules
                .unit_in_range_unit([0., 0.], 0., [15., 0.], 0., 0., [0., 0.])
                .unwrap()
        );
        assert!(
            !rules
                .unit_in_range_unit([0., 0.], 0., [17., 0.], 0., 0., [0., 0.])
                .unwrap()
        );
        assert!(
            !rules
                .unit_in_range_point([0., 0.], 0., [15., 0.], 0., [0., 0.])
                .unwrap()
        );
    }
}

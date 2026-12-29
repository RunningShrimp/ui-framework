//! Hard safety clamping and finiteness guards for PID & thermal limits (`HT-NFD2`).

/// Hard envelope bounding acceptable control parameters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SafetyBounds {
    /// Allowed proportional gain `(min, max)`.
    pub kp_range: (f32, f32),
    /// Allowed integral gain `(min, max)`.
    pub ki_range: (f32, f32),
    /// Allowed derivative gain `(min, max)`.
    pub kd_range: (f32, f32),
    /// Allowed thermal shutdown threshold `(min, max)` in Celsius.
    pub temp_limit_range_c: (f32, f32),
}

impl Default for SafetyBounds {
    fn default() -> Self {
        Self {
            kp_range: (0.1, 5.0),
            ki_range: (0.0, 2.0),
            kd_range: (0.0, 1.5),
            temp_limit_range_c: (40.0, 100.0),
        }
    }
}

/// Describes a single rejected parameter violating [`SafetyBounds`].
#[derive(Clone, Debug, PartialEq)]
pub struct BoundsViolation {
    /// Parameter field name.
    pub field: String,
    /// Rejected value (may be `NaN` or `Inf`).
    pub value: f32,
    /// Inclusive lower bound.
    pub min: f32,
    /// Inclusive upper bound.
    pub max: f32,
}

impl SafetyBounds {
    /// Validates all four control parameters, rejecting `NaN`, `Inf`, and out-of-range values.
    pub fn validate(
        &self,
        kp: f32,
        ki: f32,
        kd: f32,
        temp_limit_c: f32,
    ) -> Result<(), BoundsViolation> {
        check_field("kp", kp, self.kp_range)?;
        check_field("ki", ki, self.ki_range)?;
        check_field("kd", kd, self.kd_range)?;
        check_field("temp_limit_c", temp_limit_c, self.temp_limit_range_c)?;
        Ok(())
    }
}

fn check_field(field: &str, value: f32, range: (f32, f32)) -> Result<(), BoundsViolation> {
    let (min, max) = range;
    if !min.is_finite()
        || !max.is_finite()
        || min > max
        || !value.is_finite()
        || value < min
        || value > max
    {
        return Err(BoundsViolation {
            field: field.to_owned(),
            value,
            min,
            max,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn safety_bounds_accept_interior_and_reject_out_of_range_or_non_finite() {
        let bounds = SafetyBounds::default();
        assert!(bounds.validate(1.2, 0.4, 0.15, 85.0).is_ok());

        let high_kp = bounds.validate(12.0, 0.4, 0.15, 85.0).unwrap_err();
        assert_eq!(high_kp.field, "kp");
        assert_eq!(high_kp.min, 0.1);
        assert_eq!(high_kp.max, 5.0);

        let nan_kd = bounds.validate(1.2, 0.4, f32::NAN, 85.0).unwrap_err();
        assert_eq!(nan_kd.field, "kd");

        let inf_temp = bounds.validate(1.2, 0.4, 0.15, f32::INFINITY).unwrap_err();
        assert_eq!(inf_temp.field, "temp_limit_c");

        let neg_ki = bounds.validate(1.2, -0.01, 0.15, 85.0).unwrap_err();
        assert_eq!(neg_ki.field, "ki");
    }
}

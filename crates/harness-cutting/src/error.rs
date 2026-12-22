use thiserror::Error;

#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
pub enum CuttingError {
    #[error("{0} must be finite and greater than zero")]
    NotPositive(&'static str),
    #[error("{0} must be finite and at least zero")]
    Negative(&'static str),
    #[error("{0} must be between 1e-9 and 1e9")]
    OutOfRange(&'static str),
    #[error("flute count must be at least 1")]
    NoFlutes,
    #[error("radial engagement cannot exceed the tool diameter")]
    RadialExceedsDiameter,
    #[error("Kienzle exponent must be at least 0 and below 1")]
    KienzleExponent,
    #[error("a length of edge cannot be shorter than the height it covers")]
    EdgeShorterThanItsHeight,
    #[error("lip angle must be above 0 and at most 90 degrees")]
    LipAngle,
    #[error("Poisson's ratio must be at least 0 and below 0.5")]
    PoissonsRatio,
    #[error("a tool needs at least one section")]
    NoSections,
    #[error("{0} is too large to represent")]
    Overflow(&'static str),
}

/// Every input must lie in this range, in its own unit. Inside it no
/// intermediate product can overflow to infinity or underflow to zero.
pub const MIN_INPUT: f64 = 1e-9;
pub const MAX_INPUT: f64 = 1e9;

pub(crate) fn positive(name: &'static str, value: f64) -> Result<f64, CuttingError> {
    if !value.is_finite() || value <= 0.0 {
        Err(CuttingError::NotPositive(name))
    } else if !(MIN_INPUT..=MAX_INPUT).contains(&value) {
        Err(CuttingError::OutOfRange(name))
    } else {
        Ok(value)
    }
}

pub(crate) fn non_negative(name: &'static str, value: f64) -> Result<f64, CuttingError> {
    if !value.is_finite() || value < 0.0 {
        Err(CuttingError::Negative(name))
    } else if value > MAX_INPUT {
        Err(CuttingError::OutOfRange(name))
    } else {
        Ok(value)
    }
}

pub(crate) fn flute_count(flutes: u32) -> Result<f64, CuttingError> {
    if flutes == 0 {
        Err(CuttingError::NoFlutes)
    } else {
        Ok(f64::from(flutes))
    }
}

/// Guards a result. With inputs held to the input range this only trips on
/// a very long section list.
pub(crate) fn finite(name: &'static str, value: f64) -> Result<f64, CuttingError> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err(CuttingError::Overflow(name))
    }
}

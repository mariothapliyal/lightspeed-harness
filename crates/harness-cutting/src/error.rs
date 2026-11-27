use thiserror::Error;

#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
pub enum CuttingError {
    #[error("{0} must be finite and greater than zero")]
    NotPositive(&'static str),
    #[error("flute count must be at least 1")]
    NoFlutes,
    #[error("radial engagement cannot exceed the tool diameter")]
    RadialExceedsDiameter,
    #[error("a tool needs at least one section")]
    NoSections,
    #[error("{0} is too large to represent")]
    Overflow(&'static str),
}

pub(crate) fn positive(name: &'static str, value: f64) -> Result<f64, CuttingError> {
    if value.is_finite() && value > 0.0 {
        Ok(value)
    } else {
        Err(CuttingError::NotPositive(name))
    }
}

pub(crate) fn flute_count(flutes: u32) -> Result<f64, CuttingError> {
    if flutes == 0 {
        Err(CuttingError::NoFlutes)
    } else {
        Ok(f64::from(flutes))
    }
}

pub(crate) fn finite(name: &'static str, value: f64) -> Result<f64, CuttingError> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err(CuttingError::Overflow(name))
    }
}

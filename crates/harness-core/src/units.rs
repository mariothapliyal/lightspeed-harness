//! Lengths always carry their unit. A number on its own is refused.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum LengthUnit {
    Micrometre,
    Millimetre,
    Centimetre,
    Metre,
    Inch,
    Foot,
}

impl LengthUnit {
    pub const ALL: [LengthUnit; 6] = [
        Self::Micrometre,
        Self::Millimetre,
        Self::Centimetre,
        Self::Metre,
        Self::Inch,
        Self::Foot,
    ];

    /// Millimetres in one of this unit. Inch and foot are exact by definition.
    pub fn mm_per_unit(self) -> f64 {
        match self {
            Self::Micrometre => 0.001,
            Self::Millimetre => 1.0,
            Self::Centimetre => 10.0,
            Self::Metre => 1000.0,
            Self::Inch => 25.4,
            Self::Foot => 304.8,
        }
    }

    pub fn symbol(self) -> &'static str {
        match self {
            Self::Micrometre => "um",
            Self::Millimetre => "mm",
            Self::Centimetre => "cm",
            Self::Metre => "m",
            Self::Inch => "in",
            Self::Foot => "ft",
        }
    }

    pub fn parse(text: &str) -> Result<Self> {
        let unit = match text.trim() {
            // The micro sign and the Greek letter look the same.
            "um" | "µm" | "μm" | "micron" | "microns" => Self::Micrometre,
            "mm" => Self::Millimetre,
            "cm" => Self::Centimetre,
            "m" => Self::Metre,
            "in" | "inch" | "inches" | "\"" | "″" | "”" => Self::Inch,
            "ft" | "foot" | "feet" => Self::Foot,
            other => {
                return Err(Error::invalid(
                    "length unit",
                    format!("{other:?} is not one of um, mm, cm, m, in, ft"),
                ))
            }
        };
        Ok(unit)
    }
}

impl fmt::Display for LengthUnit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.symbol())
    }
}

impl FromStr for LengthUnit {
    type Err = Error;
    fn from_str(text: &str) -> Result<Self> {
        Self::parse(text)
    }
}

impl TryFrom<String> for LengthUnit {
    type Error = Error;
    fn try_from(value: String) -> Result<Self> {
        Self::parse(&value)
    }
}

impl From<LengthUnit> for String {
    fn from(value: LengthUnit) -> Self {
        value.symbol().to_owned()
    }
}

/// A length exactly as it was stated: the number and its unit.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "RawLength")]
pub struct Length {
    pub value: f64,
    pub unit: LengthUnit,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawLength {
    value: f64,
    unit: LengthUnit,
}

impl TryFrom<RawLength> for Length {
    type Error = Error;

    fn try_from(raw: RawLength) -> Result<Self> {
        Self::new(raw.value, raw.unit)
    }
}

impl Length {
    pub fn new(value: f64, unit: LengthUnit) -> Result<Self> {
        if !value.is_finite() {
            return Err(Error::invalid("length", "the number is not finite"));
        }
        let value = if value == 0.0 { 0.0 } else { value };
        Ok(Self { value, unit })
    }

    pub fn mm(value: f64) -> Result<Self> {
        Self::new(value, LengthUnit::Millimetre)
    }

    pub fn to_mm(self) -> f64 {
        self.value * self.unit.mm_per_unit()
    }

    /// Parses text such as `12.5 mm`, `+0.05mm` or `0.250 in`. A bare number is refused.
    pub fn parse(text: &str) -> Result<Self> {
        let text = text.trim();
        let split = text
            .char_indices()
            .find(|(_, c)| !(c.is_ascii_digit() || matches!(c, '.' | '+' | '-' | 'e' | 'E')))
            .map(|(index, _)| index);
        // An exponent letter followed by nothing numeric belongs to the unit, not the number.
        let Some(split) = split else {
            return Err(Error::invalid(
                "length",
                format!("{text:?} has no unit; state one of um, mm, cm, m, in, ft"),
            ));
        };
        let (number, unit) = text.split_at(split);
        let value: f64 = number.trim().parse().map_err(|_| {
            Error::invalid("length", format!("{text:?} does not start with a number"))
        })?;
        Self::new(value, LengthUnit::parse(unit)?)
    }
}

impl fmt::Display for Length {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.value, self.unit)
    }
}

impl Eq for Length {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_length_needs_a_unit() {
        for bad in ["12", "12.5", "", "mm", "12 furlongs", "nan mm", "inf mm"] {
            assert!(Length::parse(bad).is_err(), "{bad:?} was accepted");
        }
    }

    #[test]
    fn lengths_convert_exactly() {
        assert_eq!(Length::parse("12.5 mm").unwrap().to_mm(), 12.5);
        assert_eq!(Length::parse("+0.05mm").unwrap().to_mm(), 0.05);
        assert_eq!(Length::parse("-0.1 mm").unwrap().to_mm(), -0.1);
        assert_eq!(Length::parse("2 in").unwrap().to_mm(), 50.8);
        assert_eq!(Length::parse("1 ft").unwrap().to_mm(), 304.8);
        assert_eq!(Length::parse("1.6 um").unwrap().to_mm(), 0.0016);
        assert_eq!(Length::parse("1e1 mm").unwrap().to_mm(), 10.0);
    }

    #[test]
    fn units_round_trip_through_json() {
        let length = Length::parse("0.25 in").unwrap();
        let json = serde_json::to_string(&length).unwrap();
        assert_eq!(json, r#"{"value":0.25,"unit":"in"}"#);
        assert_eq!(serde_json::from_str::<Length>(&json).unwrap(), length);
        assert!(serde_json::from_str::<Length>(r#"{"value":1.0}"#).is_err());
        assert!(serde_json::from_str::<Length>(r#"{"value":1.0,"unit":"yd"}"#).is_err());
        assert!(serde_json::from_str::<Length>(r#"{"value":1.0,"unit":"mm","extra":1}"#).is_err());
        let neg_zero = Length::mm(-0.0).unwrap();
        let pos_zero = Length::mm(0.0).unwrap();
        assert!(!neg_zero.value.is_sign_negative());
        assert_eq!(
            crate::canonical::digest(&neg_zero).unwrap(),
            crate::canonical::digest(&pos_zero).unwrap()
        );
        let parsed_neg: Length = serde_json::from_str(r#"{"value":-0.0,"unit":"mm"}"#).unwrap();
        assert!(!parsed_neg.value.is_sign_negative());
    }
}

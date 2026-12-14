use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use thiserror::Error;

/// What a unit measures. Values convert only within one dimension.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Dimension {
    Length,
    Time,
    LinearSpeed,
    FeedPerRev,
    FeedPerTooth,
    RotationalSpeed,
    Force,
    Torque,
    Power,
    Temperature,
    Angle,
    Stress,
    Frequency,
    Area,
    Stiffness,
    Current,
    Voltage,
    Volume,
    RemovalRate,
    Mass,
    Ratio,
    Count,
}

/// A unit the readers accept. Anything else is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Unit {
    Millimetre,
    Micrometre,
    Metre,
    Inch,
    Microinch,
    Second,
    Millisecond,
    Minute,
    Hour,
    MillimetrePerMinute,
    MetrePerMinute,
    MillimetrePerSecond,
    InchPerMinute,
    SurfaceFeetPerMinute,
    MillimetrePerRev,
    InchPerRev,
    MillimetrePerTooth,
    InchPerTooth,
    RevPerMinute,
    Newton,
    Kilonewton,
    PoundForce,
    NewtonMetre,
    Watt,
    Kilowatt,
    Horsepower,
    DegreeCelsius,
    DegreeFahrenheit,
    Kelvin,
    Degree,
    Radian,
    Milliradian,
    Pascal,
    Kilopascal,
    Megapascal,
    Gigapascal,
    NewtonPerSquareMillimetre,
    Hertz,
    Kilohertz,
    SquareMillimetre,
    SquareCentimetre,
    SquareMetre,
    NewtonPerMillimetre,
    Ampere,
    Volt,
    CubicMillimetre,
    CubicCentimetre,
    CubicMillimetrePerMinute,
    CubicCentimetrePerMinute,
    Gram,
    Kilogram,
    One,
    Percent,
    Count,
}

struct Entry {
    unit: Unit,
    symbol: &'static str,
    aliases: &'static [&'static str],
    dimension: Dimension,
    /// Multiplier to the dimension's base unit (for linear dimensions).
    factor: f64,
}

const fn entry(
    unit: Unit,
    symbol: &'static str,
    aliases: &'static [&'static str],
    dimension: Dimension,
    factor: f64,
) -> Entry {
    Entry {
        unit,
        symbol,
        aliases,
        dimension,
        factor,
    }
}

const TABLE: &[Entry] = &[
    entry(Unit::Millimetre, "mm", &[], Dimension::Length, 1.0),
    entry(
        Unit::Micrometre,
        "um",
        &["µm", "μm", "micron"],
        Dimension::Length,
        0.001,
    ),
    entry(Unit::Metre, "m", &[], Dimension::Length, 1000.0),
    entry(Unit::Inch, "in", &["inch"], Dimension::Length, 25.4),
    entry(
        Unit::Microinch,
        "uin",
        &["µin", "μin", "microinch"],
        Dimension::Length,
        0.0000254,
    ),
    entry(Unit::Second, "s", &["sec"], Dimension::Time, 1.0),
    entry(Unit::Millisecond, "ms", &[], Dimension::Time, 0.001),
    entry(Unit::Minute, "min", &[], Dimension::Time, 60.0),
    entry(Unit::Hour, "h", &["hr"], Dimension::Time, 3600.0),
    entry(
        Unit::MillimetrePerMinute,
        "mm/min",
        &[],
        Dimension::LinearSpeed,
        1.0,
    ),
    entry(
        Unit::MetrePerMinute,
        "m/min",
        &[],
        Dimension::LinearSpeed,
        1000.0,
    ),
    entry(
        Unit::MillimetrePerSecond,
        "mm/s",
        &[],
        Dimension::LinearSpeed,
        60.0,
    ),
    entry(
        Unit::InchPerMinute,
        "in/min",
        &["ipm"],
        Dimension::LinearSpeed,
        25.4,
    ),
    entry(
        Unit::SurfaceFeetPerMinute,
        "sfm",
        &["SFM", "ft/min"],
        Dimension::LinearSpeed,
        304.8,
    ),
    entry(
        Unit::MillimetrePerRev,
        "mm/rev",
        &[],
        Dimension::FeedPerRev,
        1.0,
    ),
    entry(Unit::InchPerRev, "in/rev", &[], Dimension::FeedPerRev, 25.4),
    entry(
        Unit::MillimetrePerTooth,
        "mm/tooth",
        &[],
        Dimension::FeedPerTooth,
        1.0,
    ),
    entry(
        Unit::InchPerTooth,
        "in/tooth",
        &[],
        Dimension::FeedPerTooth,
        25.4,
    ),
    entry(
        Unit::RevPerMinute,
        "rpm",
        &["RPM", "rev/min", "1/min"],
        Dimension::RotationalSpeed,
        1.0,
    ),
    entry(Unit::Newton, "N", &[], Dimension::Force, 1.0),
    entry(Unit::Kilonewton, "kN", &[], Dimension::Force, 1000.0),
    entry(
        Unit::PoundForce,
        "lbf",
        &[],
        Dimension::Force,
        4.448_221_615_260_5,
    ),
    entry(
        Unit::NewtonMetre,
        "Nm",
        &["N.m", "N·m", "N*m"],
        Dimension::Torque,
        1.0,
    ),
    entry(Unit::Watt, "W", &[], Dimension::Power, 1.0),
    entry(Unit::Kilowatt, "kW", &[], Dimension::Power, 1000.0),
    entry(
        Unit::Horsepower,
        "hp",
        &["HP"],
        Dimension::Power,
        745.699_871_582_270_2,
    ),
    entry(
        Unit::DegreeCelsius,
        "degC",
        &["°C", "C"],
        Dimension::Temperature,
        1.0,
    ),
    entry(
        Unit::DegreeFahrenheit,
        "degF",
        &["°F", "F"],
        Dimension::Temperature,
        1.0,
    ),
    entry(Unit::Kelvin, "K", &[], Dimension::Temperature, 1.0),
    entry(Unit::Degree, "deg", &["°"], Dimension::Angle, 1.0),
    entry(
        Unit::Radian,
        "rad",
        &[],
        Dimension::Angle,
        180.0 / std::f64::consts::PI,
    ),
    entry(
        Unit::Milliradian,
        "mrad",
        &[],
        Dimension::Angle,
        0.18 / std::f64::consts::PI,
    ),
    entry(Unit::Pascal, "Pa", &[], Dimension::Stress, 1.0),
    entry(Unit::Kilopascal, "kPa", &[], Dimension::Stress, 1_000.0),
    entry(Unit::Megapascal, "MPa", &[], Dimension::Stress, 1_000_000.0),
    entry(
        Unit::Gigapascal,
        "GPa",
        &[],
        Dimension::Stress,
        1_000_000_000.0,
    ),
    entry(
        Unit::NewtonPerSquareMillimetre,
        "N/mm2",
        &["N/mm^2", "N/mm²"],
        Dimension::Stress,
        1_000_000.0,
    ),
    entry(Unit::Hertz, "Hz", &["1/s"], Dimension::Frequency, 1.0),
    entry(Unit::Kilohertz, "kHz", &[], Dimension::Frequency, 1_000.0),
    entry(
        Unit::SquareMillimetre,
        "mm2",
        &["mm^2", "mm²"],
        Dimension::Area,
        1.0,
    ),
    entry(
        Unit::SquareCentimetre,
        "cm2",
        &["cm^2", "cm²"],
        Dimension::Area,
        100.0,
    ),
    entry(
        Unit::SquareMetre,
        "m2",
        &["m^2", "m²"],
        Dimension::Area,
        1_000_000.0,
    ),
    entry(
        Unit::NewtonPerMillimetre,
        "N/mm",
        &[],
        Dimension::Stiffness,
        1.0,
    ),
    entry(Unit::Ampere, "A", &[], Dimension::Current, 1.0),
    entry(Unit::Volt, "V", &[], Dimension::Voltage, 1.0),
    entry(
        Unit::CubicMillimetre,
        "mm3",
        &["mm^3", "mm³"],
        Dimension::Volume,
        1.0,
    ),
    entry(
        Unit::CubicCentimetre,
        "cm3",
        &["cm^3", "cm³"],
        Dimension::Volume,
        1000.0,
    ),
    entry(
        Unit::CubicMillimetrePerMinute,
        "mm3/min",
        &["mm^3/min", "mm³/min"],
        Dimension::RemovalRate,
        1.0,
    ),
    entry(
        Unit::CubicCentimetrePerMinute,
        "cm3/min",
        &["cm^3/min", "cm³/min"],
        Dimension::RemovalRate,
        1000.0,
    ),
    entry(Unit::Gram, "g", &[], Dimension::Mass, 1.0),
    entry(Unit::Kilogram, "kg", &[], Dimension::Mass, 1000.0),
    entry(Unit::One, "1", &["ratio"], Dimension::Ratio, 1.0),
    entry(Unit::Percent, "%", &["percent"], Dimension::Ratio, 0.01),
    entry(Unit::Count, "count", &[], Dimension::Count, 1.0),
];

#[derive(Debug, Error, Clone, PartialEq)]
pub enum UnitError {
    #[error("no unit given")]
    Missing,
    #[error("unknown unit `{0}`")]
    Unknown(String),
    #[error("cannot convert {from} to {to}")]
    Incompatible { from: Unit, to: Unit },
    #[error("value is not a finite number")]
    NonFinite,
    #[error("converting {from} to {to} overflows finite floating-point range")]
    Overflow { from: Unit, to: Unit },
}

fn convert_temperature(from: Unit, value: f64, to: Unit) -> Result<f64, UnitError> {
    let celsius = match from {
        Unit::DegreeCelsius => value,
        Unit::DegreeFahrenheit => (value - 32.0) * (5.0 / 9.0),
        Unit::Kelvin => value - 273.15,
        _ => return Err(UnitError::Incompatible { from, to }),
    };
    let converted = match to {
        Unit::DegreeCelsius => celsius,
        Unit::DegreeFahrenheit => celsius * (9.0 / 5.0) + 32.0,
        Unit::Kelvin => celsius + 273.15,
        _ => return Err(UnitError::Incompatible { from, to }),
    };
    if converted.is_finite() {
        Ok(converted)
    } else {
        Err(UnitError::Overflow { from, to })
    }
}

impl Unit {
    /// Every accepted unit.
    pub fn all() -> impl Iterator<Item = Unit> {
        TABLE.iter().map(|entry| entry.unit)
    }

    /// Reads a unit symbol. Symbols are case-sensitive, as in SI.
    pub fn parse(text: &str) -> Result<Unit, UnitError> {
        let text = text.trim();
        if text.is_empty() {
            return Err(UnitError::Missing);
        }
        TABLE
            .iter()
            .find(|entry| entry.symbol == text || entry.aliases.contains(&text))
            .map(|entry| entry.unit)
            .ok_or_else(|| UnitError::Unknown(text.to_string()))
    }

    fn entry(self) -> Option<&'static Entry> {
        TABLE
            .get(self as usize)
            .filter(|entry| entry.unit == self)
            .or_else(|| TABLE.iter().find(|entry| entry.unit == self))
    }

    /// The canonical symbol, which `parse` reads back.
    pub fn symbol(self) -> &'static str {
        self.entry().map_or("?", |entry| entry.symbol)
    }

    pub fn dimension(self) -> Option<Dimension> {
        self.entry().map(|entry| entry.dimension)
    }

    /// Converts `value` from this unit to `to`, refusing non-finite values,
    /// overflow and conversions across dimensions.
    pub fn convert(self, value: f64, to: Unit) -> Result<f64, UnitError> {
        if !value.is_finite() {
            return Err(UnitError::NonFinite);
        }
        if self == to {
            return Ok(value);
        }
        match (self.entry(), to.entry()) {
            (Some(from), Some(target)) if from.dimension == target.dimension => {
                if from.dimension == Dimension::Temperature {
                    return convert_temperature(self, value, to);
                }
                let scaled = value * from.factor;
                let converted = if scaled.is_finite() {
                    scaled / target.factor
                } else {
                    value * (from.factor / target.factor)
                };
                if converted.is_finite() {
                    Ok(converted)
                } else {
                    Err(UnitError::Overflow { from: self, to })
                }
            }
            _ => Err(UnitError::Incompatible { from: self, to }),
        }
    }
}

impl fmt::Display for Unit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.symbol())
    }
}

impl Serialize for Unit {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.symbol())
    }
}

impl<'de> Deserialize<'de> for Unit {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Unit::parse(&text).map_err(serde::de::Error::custom)
    }
}

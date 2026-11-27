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
    Second,
    Millisecond,
    Minute,
    Hour,
    MillimetrePerMinute,
    MetrePerMinute,
    MillimetrePerSecond,
    InchPerMinute,
    MillimetrePerRev,
    InchPerRev,
    MillimetrePerTooth,
    InchPerTooth,
    RevPerMinute,
    Newton,
    Kilonewton,
    NewtonMetre,
    Watt,
    Kilowatt,
    DegreeCelsius,
    Degree,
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
    /// Multiplier to the dimension's base unit.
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
        Unit::NewtonMetre,
        "Nm",
        &["N.m", "N·m", "N*m"],
        Dimension::Torque,
        1.0,
    ),
    entry(Unit::Watt, "W", &[], Dimension::Power, 1.0),
    entry(Unit::Kilowatt, "kW", &[], Dimension::Power, 1000.0),
    entry(
        Unit::DegreeCelsius,
        "degC",
        &["°C", "C"],
        Dimension::Temperature,
        1.0,
    ),
    entry(Unit::Degree, "deg", &["°"], Dimension::Angle, 1.0),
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
        TABLE.iter().find(|entry| entry.unit == self)
    }

    /// The canonical symbol, which `parse` reads back.
    pub fn symbol(self) -> &'static str {
        self.entry().map_or("?", |entry| entry.symbol)
    }

    pub fn dimension(self) -> Option<Dimension> {
        self.entry().map(|entry| entry.dimension)
    }

    /// Converts `value` from this unit to `to`, refusing across dimensions.
    pub fn convert(self, value: f64, to: Unit) -> Result<f64, UnitError> {
        if self == to {
            return Ok(value);
        }
        match (self.entry(), to.entry()) {
            (Some(from), Some(target)) if from.dimension == target.dimension => {
                Ok(value * from.factor / target.factor)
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

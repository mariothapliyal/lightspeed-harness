//! Requirements and open questions about a part.
//!
//! A requirement records where it came from. Until a person confirms it, it is
//! a claim, not a fact. Anything that cannot be read with certainty becomes an
//! open question instead of a guessed value.

use serde::{Deserialize, Serialize};

use crate::canonical;
use crate::error::{Error, Result};
use crate::ids::{ActorId, Digest, PartId};
use crate::units::Length;

/// Which size of a hole or boss a dimension states.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Measure {
    Diameter,
    /// Length along the axis: the depth of a hole, the height of a boss.
    Length,
}

impl Measure {
    pub fn parse(text: &str) -> Result<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "diameter" => Ok(Self::Diameter),
            "length" | "depth" => Ok(Self::Length),
            other => Err(Error::invalid(
                "measure",
                format!("{other:?} is not diameter or length"),
            )),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum RequirementKind {
    /// A size with its allowed deviations, for example 40 +0.05/-0.05 mm.
    Dimension {
        nominal: Length,
        upper: Length,
        lower: Length,
        /// What the size measures on its feature. Without it the dimension
        /// is never checked against geometry.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        measure: Option<Measure>,
    },
    /// The roughest allowed surface, as arithmetic mean roughness Ra.
    SurfaceFinish {
        ra_max: Length,
    },
    Thread {
        designation: String,
    },
    Material {
        spec: String,
    },
    Quantity {
        count: u32,
    },
    Note {
        text: String,
    },
}

impl RequirementKind {
    /// The requirement in words, such as "thread M6" or "dimension 20 mm +0.021 mm/0 mm".
    pub fn describe(&self) -> String {
        match self {
            Self::Dimension {
                nominal,
                upper,
                lower,
                measure,
            } => {
                let what = match measure {
                    Some(Measure::Diameter) => "diameter",
                    Some(Measure::Length) => "length",
                    None => "dimension",
                };
                let signed = |deviation: &Length| {
                    let sign = if deviation.value > 0.0 { "+" } else { "" };
                    format!("{sign}{deviation}")
                };
                format!("{what} {nominal} {}/{}", signed(upper), signed(lower))
            }
            Self::SurfaceFinish { ra_max } => format!("surface finish Ra at most {ra_max}"),
            Self::Thread { designation } => format!("thread {designation}"),
            Self::Material { spec } => format!("material {spec}"),
            Self::Quantity { count } => format!("quantity {count} off"),
            Self::Note { text } => match text.char_indices().nth(MAX_NOTE_CHARS) {
                Some((cut, _)) => format!("note \"{}...\"", &text[..cut]),
                None => format!("note \"{text}\""),
            },
        }
    }
}

/// How much of a note [`RequirementKind::describe`] quotes.
const MAX_NOTE_CHARS: usize = 160;

/// Where a requirement or question came from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "from", rename_all = "snake_case")]
pub enum Source {
    /// Bytes `start..end` of a recorded artifact, quoted exactly.
    Artifact {
        artifact: Digest,
        start: u64,
        end: u64,
        excerpt: String,
    },
    /// Stated directly by a person or agent.
    Stated { by: ActorId, text: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequirementContent {
    pub part: PartId,
    /// The geometry feature it applies to, as named by a geometry inspection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feature: Option<String>,
    pub requirement: RequirementKind,
    pub source: Source,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestionContent {
    pub part: PartId,
    pub text: String,
    pub source: Source,
}

impl RequirementContent {
    pub fn id(&self) -> Result<Digest> {
        canonical::digest(self)
    }

    pub fn validate(&self) -> Result<()> {
        if let Some(feature) = &self.feature {
            if feature.trim().is_empty() {
                return Err(Error::invalid("requirement feature", "it is empty"));
            }
        }
        self.source.validate()?;
        match &self.requirement {
            RequirementKind::Dimension {
                nominal,
                upper,
                lower,
                ..
            } => {
                if nominal.to_mm() <= 0.0 {
                    return Err(Error::invalid(
                        "dimension",
                        "the nominal size must be above zero",
                    ));
                }
                if lower.to_mm() > upper.to_mm() {
                    return Err(Error::invalid(
                        "dimension",
                        format!("the lower deviation {lower} is above the upper deviation {upper}"),
                    ));
                }
                if nominal.to_mm() + lower.to_mm() <= 0.0 {
                    return Err(Error::invalid(
                        "dimension",
                        "the smallest allowed size is not above zero",
                    ));
                }
            }
            RequirementKind::SurfaceFinish { ra_max } => {
                if ra_max.to_mm() <= 0.0 {
                    return Err(Error::invalid("surface finish", "Ra must be above zero"));
                }
            }
            RequirementKind::Quantity { count } => {
                if *count == 0 {
                    return Err(Error::invalid("quantity", "it is zero"));
                }
            }
            RequirementKind::Thread { designation: text }
            | RequirementKind::Material { spec: text }
            | RequirementKind::Note { text } => {
                if text.trim().is_empty() {
                    return Err(Error::invalid("requirement", "its text is empty"));
                }
            }
        }
        Ok(())
    }
}

impl QuestionContent {
    pub fn id(&self) -> Result<Digest> {
        canonical::digest(self)
    }

    pub fn validate(&self) -> Result<()> {
        if self.text.trim().is_empty() {
            return Err(Error::invalid("question", "its text is empty"));
        }
        self.source.validate()
    }
}

impl Source {
    pub fn validate(&self) -> Result<()> {
        match self {
            Source::Artifact {
                start,
                end,
                excerpt,
                ..
            } => {
                if end <= start || excerpt.is_empty() {
                    return Err(Error::invalid("source", "the quoted range is empty"));
                }
                if (end - start) as usize != excerpt.len() {
                    return Err(Error::invalid(
                        "source",
                        "the excerpt length does not match its byte range",
                    ));
                }
            }
            Source::Stated { text, .. } => {
                if text.trim().is_empty() {
                    return Err(Error::invalid("source", "the statement is empty"));
                }
            }
        }
        Ok(())
    }

    pub fn artifact(&self) -> Option<&Digest> {
        match self {
            Source::Artifact { artifact, .. } => Some(artifact),
            Source::Stated { .. } => None,
        }
    }

    /// Checks that an artifact source quotes its artifact's bytes exactly.
    pub fn check_quote(&self, bytes: &[u8]) -> Result<()> {
        if let Source::Artifact {
            start,
            end,
            excerpt,
            ..
        } = self
        {
            let quoted = usize::try_from(*start)
                .ok()
                .zip(usize::try_from(*end).ok())
                .and_then(|(start, end)| bytes.get(start..end));
            if quoted != Some(excerpt.as_bytes()) {
                return Err(Error::invalid(
                    "source",
                    "the excerpt is not what the artifact says at that range",
                ));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dimension(nominal: &str, upper: &str, lower: &str) -> RequirementContent {
        RequirementContent {
            part: PartId::parse("plate").unwrap(),
            feature: None,
            requirement: RequirementKind::Dimension {
                nominal: Length::parse(nominal).unwrap(),
                upper: Length::parse(upper).unwrap(),
                lower: Length::parse(lower).unwrap(),
                measure: None,
            },
            source: Source::Stated {
                by: ActorId::parse("mario").unwrap(),
                text: "as drawn".to_owned(),
            },
        }
    }

    #[test]
    fn tolerances_must_make_sense() {
        assert!(dimension("20 mm", "0.05 mm", "-0.05 mm").validate().is_ok());
        assert!(dimension("0.75 in", "0.002 in", "0 in").validate().is_ok());
        assert!(dimension("20 mm", "-0.05 mm", "0.05 mm")
            .validate()
            .is_err());
        assert!(dimension("0 mm", "0.05 mm", "0 mm").validate().is_err());
        assert!(dimension("1 mm", "0 mm", "-2 mm").validate().is_err());
    }

    #[test]
    fn a_requirement_is_described_in_words() {
        let kind = |text: &str| dimension("20 mm", "0.021 mm", text).requirement.describe();
        assert_eq!(kind("0 mm"), "dimension 20 mm +0.021 mm/0 mm");
        assert_eq!(kind("-0.02 mm"), "dimension 20 mm +0.021 mm/-0.02 mm");
        let note = RequirementKind::Note {
            text: "é".repeat(MAX_NOTE_CHARS + 1),
        };
        assert_eq!(
            note.describe(),
            format!("note \"{}...\"", "é".repeat(MAX_NOTE_CHARS))
        );
    }

    #[test]
    fn a_quote_must_match_its_artifact() {
        let source = Source::Artifact {
            artifact: Digest::of(b"x"),
            start: 4,
            end: 9,
            excerpt: "Ra 16".to_owned(),
        };
        assert!(source.validate().is_ok());
        assert!(source.check_quote(b"use Ra 16 um").is_ok());
        assert!(source.check_quote(b"use Ra 32 um").is_err());
        assert!(source.check_quote(b"use").is_err());
    }
}

//! Reads a plain-text request, such as an email or the notes on a drawing,
//! into requirements and open questions.
//!
//! The reader only takes what a line states outright. Every requirement quotes
//! the line it came from and stays unconfirmed until a person confirms it. A
//! line it cannot read with certainty, such as a size with no unit or no
//! tolerance, becomes an open question rather than a guess.

use crate::error::{Error, Result};
use crate::ids::{Digest, PartId};
use crate::requirement::{Measure, QuestionContent, RequirementContent, RequirementKind, Source};
use crate::units::{Length, LengthUnit};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Proposal {
    Requirement(RequirementContent),
    Question(QuestionContent),
}

pub fn read(part: &PartId, artifact: &Digest, bytes: &[u8]) -> Result<Vec<Proposal>> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| Error::invalid("intake text", "it is not UTF-8 text"))?;
    let mut proposals = Vec::new();
    let mut offset = 0;
    for raw in text.split_inclusive('\n') {
        let start = offset + (raw.len() - raw.trim_start().len());
        offset += raw.len();
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let source = Source::Artifact {
            artifact: artifact.clone(),
            start: start as u64,
            end: (start + line.len()) as u64,
            excerpt: line.to_owned(),
        };
        for reading in read_line(line) {
            let proposal = match reading {
                Reading::Requirement(requirement) => Proposal::Requirement(RequirementContent {
                    part: part.clone(),
                    feature: None,
                    requirement,
                    source: source.clone(),
                }),
                Reading::Question(text) => Proposal::Question(QuestionContent {
                    part: part.clone(),
                    text,
                    source: source.clone(),
                }),
            };
            proposals.push(proposal);
        }
    }
    Ok(proposals)
}

enum Reading {
    Requirement(RequirementKind),
    Question(String),
}

fn read_line(line: &str) -> Vec<Reading> {
    let bare = line.trim_start_matches(['-', '*', '•']).trim();
    // ASCII lowercasing keeps byte offsets the same as in `bare`.
    let lower = bare.to_ascii_lowercase();
    if let Some(spec) = after_keyword(bare, &lower, &["material"]) {
        return vec![if spec.is_empty() {
            Reading::Question(format!(
                "The material is named but not given: {line:?}. Which material?"
            ))
        } else {
            Reading::Requirement(RequirementKind::Material {
                spec: spec.to_owned(),
            })
        }];
    }
    if let Some(rest) = after_keyword(bare, &lower, &["quantity", "qty"]) {
        return vec![match rest
            .trim_end_matches(|c: char| !c.is_ascii_digit())
            .parse::<u32>()
        {
            Ok(count) if count > 0 => Reading::Requirement(RequirementKind::Quantity { count }),
            _ => Reading::Question(format!(
                "Could not read a quantity from {line:?}. How many?"
            )),
        }];
    }
    if let Some(rest) = after_keyword(bare, &lower, &["note"]) {
        if !rest.is_empty() {
            return vec![Reading::Requirement(RequirementKind::Note {
                text: rest.to_owned(),
            })];
        }
    }
    if let Some((designation, remainder)) = thread(bare) {
        let mut out = vec![Reading::Requirement(RequirementKind::Thread {
            designation: designation.clone(),
        })];
        if has_unread_dimension(&remainder) {
            out.push(Reading::Question(format!(
                "{line:?} names thread {designation} alongside another size or tolerance. Confirm the additional requirement."
            )));
        }
        return out;
    }
    if let Some(index) = find_word(&lower, "ra") {
        let rest = bare[index + 2..].trim_start();
        let (number, after) = number_prefix(rest);
        return match (number, unit_prefix(after)) {
            (Some(value), Some(unit)) => match Length::new(value, unit) {
                Ok(ra_max) => {
                    let mut out = vec![Reading::Requirement(RequirementKind::SurfaceFinish {
                        ra_max,
                    })];
                    let trailing = skip_unit(after);
                    let leading = &bare[..index];
                    let extra = format!("{leading} {trailing}");
                    if has_unread_dimension(&extra) {
                        out.push(Reading::Question(format!(
                            "{line:?} names a surface finish alongside another size or tolerance. Confirm the additional requirement."
                        )));
                    }
                    out
                }
                Err(_) => vec![Reading::Question(format!(
                    "Could not read the finish in {line:?}."
                ))],
            },
            (Some(_), None) => vec![Reading::Question(format!(
                "The surface finish in {line:?} has no unit. Is it um or another unit?"
            ))],
            (None, _) => vec![Reading::Question(format!(
                "Could not read the finish in {line:?}. What Ra is required?"
            ))],
        };
    }
    if bare.chars().any(|c| c.is_ascii_digit()) {
        return match dimension(line, bare) {
            Some(reading) => vec![reading],
            None => Vec::new(),
        };
    }
    Vec::new()
}

fn has_unread_dimension(text: &str) -> bool {
    let normalized = text.replace("+/-", "±");
    has_another_size(&normalized)
        || (normalized.contains('±') && normalized.chars().any(|c| c.is_ascii_digit()))
}

/// `material: 6061-T6` or `Material 6061-T6` gives `6061-T6`.
fn after_keyword<'a>(bare: &'a str, lower: &str, keywords: &[&str]) -> Option<&'a str> {
    keywords.iter().find_map(|keyword| {
        let rest = lower.strip_prefix(keyword)?;
        if rest.starts_with(|c: char| c.is_alphanumeric()) {
            return None;
        }
        let rest = &bare[keyword.len()..];
        Some(rest.trim_start_matches([':', '=', ' ', '\t']).trim())
    })
}

fn find_word(lower: &str, word: &str) -> Option<usize> {
    lower
        .match_indices(word)
        .map(|(index, _)| index)
        .find(|&index| {
            let before = lower[..index].chars().next_back();
            let after = lower[index + word.len()..].chars().next();
            !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphabetic)
        })
}

/// An ISO metric thread such as `M6` or `M8x1.25`, returning the designation
/// and the rest of the line with that token removed. Avoids matching alloy
/// designations such as `M2 tool steel` or `grade M42`.
fn thread(bare: &str) -> Option<(String, String)> {
    let tokens: Vec<&str> = bare
        .split(|c: char| c.is_whitespace() || c == ',' || c == ';')
        .filter(|token| !token.is_empty())
        .collect();
    for (index, &token) in tokens.iter().enumerate() {
        let Some(rest) = token.strip_prefix('M') else {
            continue;
        };
        let (size, pitch) = match rest.split_once(['x', 'X', '×']) {
            Some((size, pitch)) => (size, Some(pitch)),
            None => (rest, None),
        };
        let numeric = |text: &str| !text.is_empty() && text.parse::<f64>().is_ok_and(|v| v > 0.0);
        if !(numeric(size) && pitch.is_none_or(numeric)) {
            continue;
        }
        if pitch.is_none() {
            let prev = index
                .checked_sub(1)
                .and_then(|i| tokens.get(i))
                .map(|w| w.to_ascii_lowercase());
            let next = tokens.get(index + 1).map(|w| w.to_ascii_lowercase());
            let alloy_context =
                matches!(prev.as_deref(), Some("grade" | "steel" | "alloy" | "hss"))
                    || matches!(next.as_deref(), Some("steel" | "tool" | "hss" | "alloy"));
            if alloy_context {
                continue;
            }
        }
        let remainder = tokens
            .iter()
            .enumerate()
            .filter(|&(i, _)| i != index)
            .map(|(_, &t)| t)
            .collect::<Vec<_>>()
            .join(" ");
        return Some((token.to_owned(), remainder));
    }
    None
}

fn dimension(line: &str, bare: &str) -> Option<Reading> {
    let text = bare.replace("+/-", "±");
    let start = text.find(|c: char| c.is_ascii_digit() || c == '.')?;
    let before = text[..start].trim_end();
    let before = before
        .strip_suffix(['Ø', '⌀'])
        .or_else(|| before.strip_suffix("dia"))
        .unwrap_or(before);
    if before.ends_with(['+', '-']) {
        return Some(question_unread(line));
    }
    let label = text.to_ascii_lowercase();
    let words: Vec<&str> = label
        .split(|c: char| !c.is_ascii_alphabetic())
        .filter(|word| !word.is_empty())
        .collect();
    let has = |wanted: &[&str]| words.iter().any(|word| wanted.contains(word));
    let says_length = has(&["depth", "depths", "deep", "length", "lengths", "long"]);
    let says_diameter =
        has(&["dia", "diameter", "diameters", "bore", "bores"]) || text.contains(['Ø', '⌀', 'ø']);
    let measure = match (says_length, says_diameter || has(&["hole", "holes"])) {
        (true, _) if says_diameter => None,
        (true, _) => Some(Measure::Length),
        (false, true) => Some(Measure::Diameter),
        (false, false) => None,
    };
    let (nominal, rest) = number_prefix(&text[start..]);
    let Some(nominal) = nominal else {
        return Some(question_unread(line));
    };
    let (nominal_unit, rest) = match unit_prefix(rest) {
        Some(unit) => (Some(unit), skip_unit(rest)),
        None => (None, rest),
    };
    let rest = rest.trim_start();
    let (upper, lower, rest) = if let Some(after) = rest.strip_prefix('±') {
        let (value, after) = number_prefix(after.trim_start());
        match value {
            Some(value) if value >= 0.0 => (value, -value, after),
            _ => return Some(question_unread(line)),
        }
    } else if rest.starts_with('+') || rest.starts_with('-') {
        let (first, after) = number_prefix(rest);
        let after = after.trim_start();
        let Some(after) = after.strip_prefix('/') else {
            return Some(question_unread(line));
        };
        let (second, after) = number_prefix(after.trim_start());
        match (first, second) {
            (Some(a), Some(b)) => (a.max(b), a.min(b), after),
            _ => return Some(question_unread(line)),
        }
    } else {
        if has_another_size(rest) {
            return Some(Reading::Question(format!(
                "{line:?} gives more than one size and no tolerance. Which size applies, and what tolerance?"
            )));
        }
        let unit = nominal_unit.or_else(|| unit_prefix(rest));
        return Some(Reading::Question(match unit {
            Some(_) => format!("{line:?} gives a size but no tolerance. What tolerance applies?"),
            None => {
                format!("{line:?} gives a number with no unit or tolerance. What does it require?")
            }
        }));
    };
    if has_another_size(rest) {
        return Some(Reading::Question(format!(
            "{line:?} gives more than one size. Which one applies?"
        )));
    }
    let tolerance_unit = unit_prefix(rest.trim_start());
    if tolerance_unit.is_none() && !unit_word(rest).is_empty() {
        return Some(Reading::Question(format!(
            "{line:?} gives its tolerance in {:?}, which is not um, mm, cm, m, in or ft. Which unit is meant?",
            unit_word(rest)
        )));
    }
    let unit = match (nominal_unit, tolerance_unit) {
        (Some(a), Some(b)) if a != b => {
            return Some(Reading::Question(format!(
                "{line:?} mixes units {a} and {b}. Which is meant?"
            )))
        }
        (Some(unit), _) | (None, Some(unit)) => unit,
        (None, None) => {
            return Some(Reading::Question(format!(
                "{line:?} gives a size with no unit. Which unit?"
            )))
        }
    };
    Some(
        match (
            Length::new(nominal, unit),
            Length::new(upper, unit),
            Length::new(lower, unit),
        ) {
            (Ok(nominal), Ok(upper), Ok(lower)) => {
                Reading::Requirement(RequirementKind::Dimension {
                    nominal,
                    upper,
                    lower,
                    measure,
                })
            }
            _ => question_unread(line),
        },
    )
}

fn question_unread(line: &str) -> Reading {
    Reading::Question(format!("Could not read {line:?}. What does it require?"))
}

fn number_prefix(text: &str) -> (Option<f64>, &str) {
    let end = text
        .char_indices()
        .find(|&(index, c)| {
            !(c.is_ascii_digit() || c == '.' || (index == 0 && (c == '+' || c == '-')))
        })
        .map_or(text.len(), |(index, _)| index);
    (
        text[..end].parse().ok().filter(|v: &f64| v.is_finite()),
        &text[end..],
    )
}

fn unit_word(text: &str) -> String {
    text.trim_start()
        .chars()
        .take_while(|c| c.is_alphabetic() || *c == 'µ' || *c == '"')
        .collect()
}

/// Whether the text offers another size: "or 25", or a number with a
/// length unit such as "25 mm".
fn has_another_size(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let offers_alternative = lower.match_indices("or").any(|(at, _)| {
        let before = lower[..at].chars().next_back();
        let after = lower[at + 2..].trim_start();
        !before.is_some_and(|c| c.is_alphanumeric())
            && after.starts_with(|c: char| c.is_ascii_digit() || c == '.')
    });
    if offers_alternative {
        return true;
    }
    let mut previous = ' ';
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    chars.iter().enumerate().any(|(at, &(index, c))| {
        let digit_next = chars
            .get(at + 1)
            .is_some_and(|&(_, next)| next.is_ascii_digit());
        let starts = (c.is_ascii_digit() || (c == '.' && digit_next))
            && !(previous.is_ascii_digit() || previous == '.');
        previous = c;
        starts && {
            let (value, rest) = number_prefix(&text[index..]);
            value.is_some() && unit_prefix(rest.trim_start()).is_some()
        }
    })
}

fn unit_prefix(text: &str) -> Option<LengthUnit> {
    LengthUnit::parse(&unit_word(text)).ok()
}

fn skip_unit(text: &str) -> &str {
    let text = text.trim_start();
    let end = text
        .char_indices()
        .find(|&(_, c)| !(c.is_alphabetic() || c == 'µ' || c == '"'))
        .map_or(text.len(), |(index, _)| index);
    &text[end..]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(text: &str) -> Vec<std::result::Result<RequirementKind, String>> {
        let part = PartId::parse("plate").unwrap();
        read(&part, &Digest::of(text.as_bytes()), text.as_bytes())
            .unwrap()
            .into_iter()
            .map(|proposal| match proposal {
                Proposal::Requirement(content) => {
                    content.validate().unwrap();
                    let Source::Artifact {
                        start,
                        end,
                        excerpt,
                        ..
                    } = &content.source
                    else {
                        panic!("intake sources quote the artifact")
                    };
                    assert_eq!(&text[*start as usize..*end as usize], excerpt);
                    Ok(content.requirement)
                }
                Proposal::Question(question) => Err(question.text),
            })
            .collect()
    }

    fn mm(text: &str) -> Length {
        Length::parse(text).unwrap()
    }

    #[test]
    fn reads_what_lines_state() {
        let text = "Hi,\n\nPlease quote:\n- Hole: Ø20 +0.021/0 mm\n- Length 100 ± 0.1 mm\n  Width: 60 +/- 0.2 mm\nMaterial: 6061-T6\nQty: 25 off\nTapped M6x1.0 both ends\nRa 1.6 um on the bore\n";
        let got = kinds(text);
        assert_eq!(
            got,
            vec![
                Ok(RequirementKind::Dimension {
                    nominal: mm("20 mm"),
                    upper: mm("0.021 mm"),
                    lower: mm("0 mm"),
                    measure: Some(Measure::Diameter)
                }),
                Ok(RequirementKind::Dimension {
                    nominal: mm("100 mm"),
                    upper: mm("0.1 mm"),
                    lower: mm("-0.1 mm"),
                    measure: Some(Measure::Length)
                }),
                Ok(RequirementKind::Dimension {
                    nominal: mm("60 mm"),
                    upper: mm("0.2 mm"),
                    lower: mm("-0.2 mm"),
                    measure: None
                }),
                Ok(RequirementKind::Material {
                    spec: "6061-T6".to_owned()
                }),
                Ok(RequirementKind::Quantity { count: 25 }),
                Ok(RequirementKind::Thread {
                    designation: "M6x1.0".to_owned()
                }),
                Ok(RequirementKind::SurfaceFinish {
                    ra_max: mm("1.6 um")
                }),
            ]
        );
    }

    #[test]
    fn inches_are_kept_as_stated() {
        let got = kinds("Bore 0.750 +0.002/-0.000 in\n");
        assert_eq!(
            got,
            vec![Ok(RequirementKind::Dimension {
                nominal: mm("0.75 in"),
                upper: mm("0.002 in"),
                lower: mm("0 in"),
                measure: Some(Measure::Diameter)
            })]
        );
    }

    #[test]
    fn unclear_lines_become_questions_not_guesses() {
        let got = kinds(
            "Thickness 10 ± 0.1\nWidth 60 mm\nRa 0.8\nOverall 12 mm ± 0.1 in\nBore 20 mm ± 1 mil\nBore 20 mm ±0.1 mm or 25 mm ±0.2 mm\nBore 20 mm ±0.1 mm or 25\nBore 1 mm ±0.1 mm, .5 mm\nBore 20 mm ±0.1 or 25\n20 mm or 25 mm\n",
        );
        assert_eq!(got.len(), 10);
        for (entry, expected) in got.iter().zip([
            "no unit",
            "no tolerance",
            "no unit",
            "mixes units",
            "\"mil\"",
            "more than one size",
            "more than one size",
            "more than one size",
            "more than one size",
            "more than one size",
        ]) {
            let question = entry.as_ref().expect_err("should be a question");
            assert!(question.contains(expected), "{question}");
        }
    }

    #[test]
    fn depth_is_a_length_not_a_diameter() {
        let measures: Vec<_> = kinds(
            "Hole depth 10 mm ±0.1 mm\nHole 10 mm ±0.1 mm deep\nBore depth 12 mm ±0.1 mm\nBore 20 mm ±0.1 mm (see Detail 2)\nØ20 mm ±0.1 mm (see longitudinal section)\nRadial slot 5 mm ±0.1 mm\nHole depths: 10 mm ±0.1 mm\nBore 20 mm ±0.1 mm (see Detail 2 or Detail 3)\n",
        )
        .into_iter()
        .map(|kind| match kind {
            Ok(RequirementKind::Dimension { measure, .. }) => measure,
            other => panic!("{other:?}"),
        })
        .collect();
        assert_eq!(
            measures,
            vec![
                Some(Measure::Length),
                Some(Measure::Length),
                None,
                Some(Measure::Diameter),
                Some(Measure::Diameter),
                None,
                Some(Measure::Length),
                Some(Measure::Diameter)
            ]
        );
    }

    #[test]
    fn non_ascii_text_keeps_its_byte_offsets() {
        let got = kinds("Ä°TEM İ Ra\u{a0}1.6 um\n");
        assert_eq!(
            got,
            vec![Ok(RequirementKind::SurfaceFinish {
                ra_max: mm("1.6 um")
            })]
        );
    }

    #[test]
    fn thread_and_ra_lines_with_extra_dimensions_raise_questions_and_tool_steel_is_not_a_thread() {
        let got = kinds("M6x1.0 tapped hole, 12 ±0.2 mm deep\n");
        assert_eq!(got.len(), 2, "{got:?}");
        assert_eq!(
            got[0],
            Ok(RequirementKind::Thread {
                designation: "M6x1.0".to_owned()
            })
        );
        assert!(got[1].is_err(), "{got:?}");

        let got = kinds("Bore 20 ±0.05 mm, Ra 1.6 um\n");
        assert_eq!(got.len(), 2, "{got:?}");
        assert_eq!(
            got[0],
            Ok(RequirementKind::SurfaceFinish {
                ra_max: mm("1.6 um")
            })
        );
        assert!(got[1].is_err(), "{got:?}");

        let steel = kinds("Use M2 tool steel\n");
        assert!(
            !steel
                .iter()
                .any(|item| matches!(item, Ok(RequirementKind::Thread { .. }))),
            "{steel:?}"
        );
    }
}

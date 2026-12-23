//! Reads a plain-text request, such as an email or the notes on a drawing,
//! into requirements and open questions.
//!
//! The reader only takes what a line states outright. Every requirement quotes
//! the line it came from and stays unconfirmed until a person confirms it. A
//! line about the part that it cannot read with certainty, such as a size with
//! no unit or no tolerance, becomes an open question rather than a guess. Every
//! other line is handed back unread, so that nothing is passed over in silence.

mod scan;

use crate::error::{Error, Result};
use crate::ids::{Digest, PartId};
use crate::requirement::{Measure, QuestionContent, RequirementContent, RequirementKind, Source};
use crate::units::{Length, LengthUnit};
use scan::{
    after_a_tolerance, concerns_a_part, find_word, has_diameter_sign, has_word, names_a_size,
    number, number_or_fraction, says_radius, starts_with_diameter_sign, starts_with_digit, unit,
    unit_word,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Proposal {
    Requirement(RequirementContent),
    Question(QuestionContent),
}

/// What a request says, as far as it can be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Intake {
    pub proposals: Vec<Proposal>,
    pub unread: Vec<UnreadLine>,
}

/// A line that nothing was taken from: a greeting, an address, or something
/// the part needs that the reader has no words for.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct UnreadLine {
    /// Counted from 1.
    pub line: usize,
    pub text: String,
}

pub fn read(part: &PartId, artifact: &Digest, bytes: &[u8]) -> Result<Intake> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| Error::invalid("intake text", "it is not UTF-8 text"))?;
    let mut proposals: Vec<Proposal> = Vec::new();
    let mut unread = Vec::new();
    let mut offset = 0;
    for (index, raw) in text.split_inclusive('\n').enumerate() {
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
        let question = |text| {
            Proposal::Question(QuestionContent {
                part: part.clone(),
                text,
                source: source.clone(),
            })
        };
        let readings = read_line(line);
        if readings.is_empty() {
            unread.push(UnreadLine {
                line: index + 1,
                text: line.to_owned(),
            });
        }
        for reading in readings {
            let requirement = match reading {
                Reading::Requirement(requirement) => requirement,
                Reading::Question(text) => {
                    proposals.push(question(text));
                    continue;
                }
            };
            let content = RequirementContent {
                part: part.clone(),
                feature: None,
                requirement,
                source: source.clone(),
            };
            proposals.push(match content.validate() {
                Ok(()) => Proposal::Requirement(content),
                Err(why) => question(format!(
                    "Could not take {line:?} as it reads: {why}. What does it require?"
                )),
            });
        }
    }
    for kind in [is_material, is_quantity] {
        settle(&mut proposals, kind);
    }
    Ok(Intake { proposals, unread })
}

fn is_material(kind: &RequirementKind) -> bool {
    matches!(kind, RequirementKind::Material { .. })
}

fn is_quantity(kind: &RequirementKind) -> bool {
    matches!(kind, RequirementKind::Quantity { .. })
}

/// A part has one material and one quantity. A line that says the same again
/// is dropped; lines that differ, as when a reply quotes an older email, become
/// one question in place of them all.
fn settle(proposals: &mut Vec<Proposal>, kind: fn(&RequirementKind) -> bool) {
    let mut said: Vec<RequirementContent> = Vec::new();
    let mut place = None;
    let mut at = 0;
    proposals.retain(|proposal| {
        let index = at;
        at += 1;
        let Proposal::Requirement(content) = proposal else {
            return true;
        };
        if !kind(&content.requirement) {
            return true;
        }
        let new = said
            .iter()
            .all(|earlier| earlier.requirement != content.requirement);
        if new {
            said.push(content.clone());
        }
        let first = place.is_none();
        place.get_or_insert(index);
        first
    });
    let (Some(place), Some(last)) = (place, said.last()) else {
        return;
    };
    if said.len() > 1 {
        let lines: Vec<String> = said
            .iter()
            .map(|content| match &content.source {
                Source::Artifact { excerpt, .. } => format!("{excerpt:?}"),
                Source::Stated { text, .. } => format!("{text:?}"),
            })
            .collect();
        // Nothing before the first of them was dropped, so it is still there.
        proposals[place] = Proposal::Question(QuestionContent {
            part: last.part.clone(),
            text: format!("These lines disagree: {}. Which applies?", lines.join(", ")),
            source: last.source.clone(),
        });
    }
}

enum Reading {
    Requirement(RequirementKind),
    Question(String),
}

/// The line without what an email or a list puts before it: `>`, a bullet, `1.`
fn bare(line: &str) -> &str {
    let bare =
        line.trim_start_matches(|c: char| matches!(c, '>' | '-' | '*' | '•') || c.is_whitespace());
    let digits = bare.len() - bare.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let numbered = (1..=2).contains(&digits)
        && bare[digits..].starts_with(['.', ')'])
        && bare[digits + 1..].starts_with(char::is_whitespace);
    if numbered {
        bare[digits + 1..].trim()
    } else {
        bare.trim()
    }
}

fn read_line(line: &str) -> Vec<Reading> {
    let bare = bare(line);
    if let Some((rest, _)) = after_keyword(bare, &["note", "notes"]) {
        if !rest.is_empty() {
            return vec![Reading::Requirement(RequirementKind::Note {
                text: rest.to_owned(),
            })];
        }
    }
    clauses(bare)
        .into_iter()
        .flat_map(|clause| read_clause(line, clause))
        .collect()
}

/// A line cut at each comma or semicolon that a new subject follows, such as
/// "Material: 6061-T6, qty 25" or "Length 100 ±0.1 mm, bore Ø20 ±0.05 mm".
fn clauses(bare: &str) -> Vec<&str> {
    const SUBJECTS: [&str; 18] = [
        "bore",
        "depth",
        "dia",
        "diameter",
        "height",
        "hole",
        "holes",
        "length",
        "material",
        "overall",
        "qty",
        "quantity",
        "ra",
        "radius",
        "slot",
        "thickness",
        "thread",
        "width",
    ];
    const MOST_CLAUSES: usize = 12;
    let mut out = Vec::new();
    let mut from = 0;
    for (at, separator) in bare.match_indices([',', ';']) {
        let next = bare[at + separator.len()..].trim_start();
        let word = unit_word(next).to_ascii_lowercase();
        if SUBJECTS.contains(&word.as_str()) || starts_with_diameter_sign(next) {
            out.push(bare[from..at].trim());
            from = at + separator.len();
        }
    }
    out.push(bare[from..].trim());
    // Each piece quotes the whole line, so a line of thousands is left whole.
    if out.len() > MOST_CLAUSES {
        return vec![bare];
    }
    out
}

fn read_clause(line: &str, bare: &str) -> Vec<Reading> {
    if let Some(reading) = material(line, bare).or_else(|| quantity(line, bare)) {
        return vec![reading];
    }
    if let Some(readings) = thread(line, bare).or_else(|| finish(line, bare)) {
        return readings;
    }
    if bare.contains(|c: char| c.is_ascii_digit()) {
        let text = bare.replace("+/-", "±");
        if concerns_a_part(&text) {
            return vec![dimension(line, &text)];
        }
    }
    Vec::new()
}

/// `material: 6061-T6` or `Material 6061-T6` gives `6061-T6` and whether a
/// `:` or `=` set it apart from the word.
fn after_keyword<'a>(bare: &'a str, keywords: &[&str]) -> Option<(&'a str, bool)> {
    keywords.iter().find_map(|keyword| {
        let word = bare.get(..keyword.len())?;
        let rest = &bare[keyword.len()..];
        if !word.eq_ignore_ascii_case(keyword) || rest.starts_with(char::is_alphanumeric) {
            return None;
        }
        let set_apart = rest.trim_start().starts_with([':', '=']);
        Some((
            rest.trim_start_matches([':', '=', ' ', '\t']).trim(),
            set_apart,
        ))
    })
}

fn material(line: &str, bare: &str) -> Option<Reading> {
    /// What a material can start with, when no colon says that it does.
    const MATERIALS: [&str; 24] = [
        "abs",
        "acetal",
        "acrylic",
        "alloy",
        "aluminium",
        "aluminum",
        "brass",
        "bronze",
        "cast",
        "copper",
        "delrin",
        "hdpe",
        "mild",
        "nylon",
        "peek",
        "plastic",
        "polycarbonate",
        "pom",
        "ptfe",
        "pvc",
        "stainless",
        "steel",
        "titanium",
        "tool",
    ];
    let (spec, set_apart) = after_keyword(bare, &["material"])?;
    // "Material: 6061-T6." ends a sentence.
    let spec = spec.trim_end_matches('.').trim_end();
    if spec.is_empty() {
        return Some(Reading::Question(format!(
            "The material is named but not given: {line:?}. Which material?"
        )));
    }
    // "Material thickness 10 mm" and "Material certificates required" are not one.
    let first = spec.split_whitespace().next().unwrap_or_default();
    let named = first.contains(|c: char| c.is_ascii_digit())
        || MATERIALS.contains(&first.to_ascii_lowercase().as_str());
    if !(set_apart || named) {
        return None;
    }
    let choice = find_word(&spec.to_ascii_lowercase(), "or").is_some_and(|at| {
        spec[at + 2..]
            .split_whitespace()
            .next()
            .is_some_and(|next| next.contains(|c: char| c.is_ascii_digit()))
    });
    Some(if choice {
        Reading::Question(format!(
            "{line:?} gives more than one material. Which applies?"
        ))
    } else {
        Reading::Requirement(RequirementKind::Material {
            spec: spec.to_owned(),
        })
    })
}

fn quantity(line: &str, bare: &str) -> Option<Reading> {
    let (rest, _) = after_keyword(bare, &["quantity", "qty"])?;
    let end = rest
        .find(|c: char| !(c.is_ascii_digit() || c == ','))
        .unwrap_or(rest.len());
    let (figure, after) = rest.split_at(end);
    // "1,000" is a thousand; "25,50" is two numbers or half of something.
    let mut groups = figure.trim_end_matches(',').split(',');
    let grouped = groups
        .next()
        .is_some_and(|first| figure.len() == first.len() || (1..=3).contains(&first.len()))
        && groups.all(|group| group.len() == 3);
    let after = after.trim().trim_end_matches('.').to_ascii_lowercase();
    let counted = matches!(
        after.as_str(),
        "" | "off"
            | "pc"
            | "pcs"
            | "piece"
            | "pieces"
            | "part"
            | "parts"
            | "ea"
            | "each"
            | "unit"
            | "units"
    );
    let count = figure.replace(',', "").parse::<u32>().ok();
    Some(
        match count.filter(|&count| count > 0 && grouped && counted) {
            Some(count) => Reading::Requirement(RequirementKind::Quantity { count }),
            None => Reading::Question(format!(
                "Could not read a quantity from {line:?}. How many?"
            )),
        },
    )
}

/// An ISO metric thread such as `M6`, `M8x1.25` or `M6 x 0.75`: its
/// designation, the text around it, and whether a number after an `x` is too
/// large to be its pitch, as in `M6 x 20`.
fn find_thread(bare: &str) -> Option<(String, String, bool)> {
    for (at, _) in bare.match_indices('M') {
        if bare[..at].ends_with(char::is_alphanumeric) || !starts_with_digit(&bare[at + 1..]) {
            continue;
        }
        let (Some(size), after) = number(&bare[at + 1..]) else {
            continue;
        };
        let size_text = &bare[at + 1..bare.len() - after.len()];
        let mut designation = format!("M{}", size_text.trim_end_matches('.'));
        let mut rest = after;
        let mut not_a_pitch = false;
        if let Some(times) = after.trim_start().strip_prefix(['x', 'X', '×']) {
            let times = times.trim_start();
            if let (true, (Some(pitch), beyond)) = (starts_with_digit(times), number(times)) {
                // The coarsest ISO pitch is a quarter of the diameter.
                if pitch > 0.0 && pitch <= 0.3 * size {
                    let text = &times[..times.len() - beyond.len()];
                    designation.push('x');
                    designation.push_str(text.trim_end_matches('.'));
                    rest = beyond;
                    // A tolerance class, as in M6x1-6H.
                    if let Some(class) = beyond.strip_prefix('-').filter(|c| starts_with_digit(c)) {
                        let end = class
                            .find(|c: char| !c.is_ascii_alphanumeric())
                            .unwrap_or(class.len());
                        designation.push('-');
                        designation.push_str(&class[..end]);
                        rest = &class[end..];
                    }
                } else {
                    not_a_pitch = true;
                }
            }
        }
        if size <= 0.0 || (rest.starts_with(char::is_alphanumeric) && !not_a_pitch) {
            continue;
        }
        return Some((designation, format!("{} {rest}", &bare[..at]), not_a_pitch));
    }
    None
}

fn thread(line: &str, bare: &str) -> Option<Vec<Reading>> {
    let (designation, around, not_a_pitch) = find_thread(bare)?;
    if !designation.contains('x') {
        // "M2 tool steel" and "grade M42" are alloys.
        let at = bare.find(designation.as_str())?;
        let next = unit_word(bare[at + designation.len()..].trim_start_matches([',', ' ']));
        let previous = scan::words(&bare[..at]).pop().unwrap_or_default();
        if ["grade", "steel", "alloy", "hss"].contains(&previous.as_str())
            || ["steel", "tool", "hss", "alloy"].contains(&next.to_ascii_lowercase().as_str())
        {
            return None;
        }
    }
    let cut = has_word(bare, &["tap", "tapped", "thread", "threaded", "threads"]);
    if !cut
        && has_word(
            bare,
            &["bolt", "bolts", "clearance", "screw", "screws", "suit"],
        )
    {
        return Some(vec![Reading::Question(format!(
            "{line:?} names {designation} as the screw a hole takes, not as a thread to cut. What hole size and tolerance?"
        ))]);
    }
    let mut out = vec![Reading::Requirement(RequirementKind::Thread {
        designation: designation.clone(),
    })];
    let around = around.replace("+/-", "±");
    if not_a_pitch || names_a_size(&around) || find_thread(&around).is_some() {
        out.push(Reading::Question(format!(
            "{line:?} names thread {designation} alongside another size or tolerance. Confirm the additional requirement."
        )));
    }
    Some(out)
}

fn finish(line: &str, bare: &str) -> Option<Vec<Reading>> {
    /// Rougher than this is a unit slip: "Ra 0.8 mm" means micrometres.
    const ROUGHEST_MM: f64 = 0.05;
    let index = find_word(&bare.to_ascii_lowercase(), "ra")?;
    let (value, after) =
        number(bare[index + 2..].trim_start_matches([':', '=', ' ', '\t', '\u{a0}']));
    let Some(value) = value else {
        return Some(vec![Reading::Question(format!(
            "Could not read the finish in {line:?}. What Ra is required?"
        ))]);
    };
    let stated = unit(after).and_then(|(unit, rest)| Some((Length::new(value, unit).ok()?, rest)));
    Some(match stated {
        None => vec![Reading::Question(format!(
            "The surface finish in {line:?} has no unit. Is it um or another unit?"
        ))],
        Some((ra_max, _)) if ra_max.to_mm() > ROUGHEST_MM => vec![Reading::Question(format!(
            "The surface finish in {line:?} is {ra_max}, rougher than a saw leaves. Is it um?"
        ))],
        Some((ra_max, rest)) => {
            let mut out = vec![Reading::Requirement(RequirementKind::SurfaceFinish {
                ra_max,
            })];
            let around = format!("{} {rest}", &bare[..index]).replace("+/-", "±");
            if names_a_size(&around) {
                out.push(Reading::Question(format!(
                    "{line:?} names a surface finish alongside another size or tolerance. Confirm the additional requirement."
                )));
            }
            out
        }
    })
}

/// What the size in a text measures, if its words say.
fn measure(text: &str) -> Option<Measure> {
    let says_length = has_word(
        text,
        &["depth", "depths", "deep", "length", "lengths", "long"],
    );
    let says_diameter = has_diameter_sign(text)
        || has_word(text, &["dia", "diameter", "diameters", "bore", "bores"]);
    match (says_length, says_diameter) {
        (true, true) => None,
        (true, false) => Some(Measure::Length),
        (false, true) => Some(Measure::Diameter),
        (false, false) => has_word(text, &["hole", "holes"]).then_some(Measure::Diameter),
    }
}

/// A size and its tolerance, or what is missing from them.
fn dimension(line: &str, text: &str) -> Reading {
    match read_dimension(line, text) {
        Ok(requirement) => Reading::Requirement(requirement),
        Err(question) => Reading::Question(question),
    }
}

fn read_dimension(line: &str, text: &str) -> std::result::Result<RequirementKind, String> {
    let unread = || {
        let comma = line.match_indices(',').any(|(at, _)| {
            line[..at].ends_with(|c: char| c.is_ascii_digit()) && starts_with_digit(&line[at + 1..])
        });
        let hint = if comma {
            " Is the comma a decimal point?"
        } else {
            ""
        };
        format!("Could not read {line:?}. What does it require?{hint}")
    };
    let start = text
        .find(|c: char| c.is_ascii_digit() || c == '.')
        .ok_or_else(unread)?;
    if text[..start].trim_end().ends_with('±') {
        return Err(format!(
            "{line:?} gives a tolerance and no size. Which sizes does it apply to?"
        ));
    }
    if text[..start].trim_end().ends_with(['+', '-']) {
        return Err(unread());
    }
    let (nominal, rest) = number_or_fraction(&text[start..]);
    let nominal = nominal.ok_or_else(unread)?;
    let (nominal_unit, rest) = match unit(rest) {
        Some((unit, rest)) => (Some(unit), rest),
        None => (None, rest),
    };
    let rest = rest.trim_start();
    let (upper, lower, rest) = if let Some(after) = rest.strip_prefix('±') {
        match number_or_fraction(after.trim_start()) {
            (Some(value), after) if value >= 0.0 => (value, -value, after),
            _ => return Err(unread()),
        }
    } else if rest.starts_with(['+', '-']) {
        let (first, after) = number(rest);
        let after = after.trim_start().strip_prefix('/').ok_or_else(unread)?;
        match (first, number(after.trim_start())) {
            (Some(a), (Some(b), after)) => (a.max(b), a.min(b), after),
            _ => return Err(unread()),
        }
    } else if names_a_size(rest) {
        return Err(format!(
            "{line:?} gives more than one size and no tolerance. Which size applies, and what tolerance?"
        ));
    } else if nominal_unit.is_some() {
        return Err(format!(
            "{line:?} gives a size but no tolerance. What tolerance applies?"
        ));
    } else {
        return Err(format!(
            "{line:?} gives a number with no unit or tolerance. What does it require?"
        ));
    };
    let (tolerance_unit, rest) = match unit(rest) {
        Some((unit, rest)) => (Some(unit), rest),
        None => (None, rest),
    };
    if names_a_size(rest) {
        return Err(format!(
            "{line:?} gives more than one size. Which one applies?"
        ));
    }
    if let Some(other) = after_a_tolerance(rest) {
        return Err(format!(
            "{line:?} gives its tolerance with {other:?} after it, so it is not a plain length. What tolerance applies?"
        ));
    }
    let measure = measure(text);
    if measure == Some(Measure::Diameter) && says_radius(text, start) {
        return Err(format!(
            "{line:?} gives the radius of a hole. What is its diameter, and with what tolerance?"
        ));
    }
    let unit = tolerance_in(line, nominal_unit, tolerance_unit, unit_word(rest))?;
    let length = |value| Length::new(value, unit).map_err(|_| unread());
    Ok(RequirementKind::Dimension {
        nominal: length(nominal)?,
        upper: length(upper)?,
        lower: length(lower)?,
        measure,
    })
}

/// The one unit of a size and its tolerance. `word` follows the tolerance when
/// no unit does.
fn tolerance_in(
    line: &str,
    nominal: Option<LengthUnit>,
    tolerance: Option<LengthUnit>,
    word: &str,
) -> std::result::Result<LengthUnit, String> {
    match (nominal, tolerance) {
        (Some(a), Some(b)) if a != b => Err(format!(
            "{line:?} mixes units {a} and {b}. Which is meant?"
        )),
        (_, Some(unit)) => Ok(unit),
        (_, None) if !word.is_empty() && word != "in" => Err(format!(
            "{line:?} gives its tolerance in {word:?}, which is not um, mm, cm, m, in or ft. Which unit is meant?"
        )),
        (Some(unit), None) => Ok(unit),
        (None, None) => Err(format!("{line:?} gives a size with no unit. Which unit?")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(text: &str) -> Vec<std::result::Result<RequirementKind, String>> {
        let part = PartId::parse("plate").unwrap();
        read(&part, &Digest::of(text.as_bytes()), text.as_bytes())
            .unwrap()
            .proposals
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

    /// `nominal` ± `tolerance` in one unit.
    fn size(
        nominal: f64,
        tolerance: f64,
        unit: &str,
        measure: Option<Measure>,
    ) -> std::result::Result<RequirementKind, String> {
        let unit = LengthUnit::parse(unit).unwrap();
        let length = |value| Length::new(value, unit).unwrap();
        Ok(RequirementKind::Dimension {
            nominal: length(nominal),
            upper: length(tolerance),
            lower: length(-tolerance),
            measure,
        })
    }

    fn thread_of(designation: &str) -> std::result::Result<RequirementKind, String> {
        Ok(RequirementKind::Thread {
            designation: designation.to_owned(),
        })
    }

    fn count(count: u32) -> std::result::Result<RequirementKind, String> {
        Ok(RequirementKind::Quantity { count })
    }

    fn made_of(spec: &str) -> std::result::Result<RequirementKind, String> {
        Ok(RequirementKind::Material {
            spec: spec.to_owned(),
        })
    }

    /// Each line gives the value it states, or a question holding these words.
    #[test]
    fn lines_people_send_give_the_right_value_or_a_question() {
        let asks = |text: &str| Err(text.to_owned());
        let length = Some(Measure::Length);
        let bore = Some(Measure::Diameter);
        for (line, expected) in [
            // Fractions and inches.
            ("Width 2-1/2 in", vec![asks("no tolerance")]),
            ("Width 2-1/2\" +/-0.01", vec![size(2.5, 0.01, "in", None)]),
            (
                "Width 2 1/2” ±1/64",
                vec![size(2.5, 1.0 / 64.0, "in", None)],
            ),
            (
                "Length 1-1/2 in ±0.005 in",
                vec![size(1.5, 0.005, "in", length)],
            ),
            ("Width 2/3 in ±0.01", vec![asks("Could not read")]),
            ("Bore 20 ±0.05 in both plates", vec![asks("no unit")]),
            (
                "Bore 0.75 ±0.005 in deep",
                vec![size(0.75, 0.005, "in", None)],
            ),
            ("Slot 0.5 in wide ±0.01 in", vec![asks("no tolerance")]),
            // Commas in numbers.
            ("10 mm ±0,1", vec![asks("decimal point")]),
            ("Bore 20,5 mm ±0.1 mm", vec![asks("decimal point")]),
            // Threads.
            ("Tapped M6 x 0.75 both ends", vec![thread_of("M6x0.75")]),
            ("Tapped M10×1.25-6H", vec![thread_of("M10x1.25-6H")]),
            ("M6 clearance holes, 4 off", vec![asks("not as a thread")]),
            ("Hole to suit M8 bolt", vec![asks("not as a thread")]),
            ("Tapped M6 for screws", vec![thread_of("M6")]),
            (
                "Tapped M6 x 20",
                vec![thread_of("M6"), asks("another size")],
            ),
            (
                "Tapped M6, 12 deep",
                vec![thread_of("M6"), asks("another size")],
            ),
            (
                "Tapped M6 and M8",
                vec![thread_of("M6"), asks("another size")],
            ),
            // Quantities.
            ("Qty: 5k", vec![asks("How many")]),
            ("Quantity: 2 dozen", vec![asks("How many")]),
            ("Qty: 50 approx", vec![asks("How many")]),
            ("Qty: 25 / 50 / 100", vec![asks("How many")]),
            ("Qty: 25,50", vec![asks("How many")]),
            ("Qty: 1,000 pcs", vec![count(1000)]),
            ("Quantity = 12 off.", vec![count(12)]),
            // Materials.
            (
                "Material: 6061-T6, qty 25",
                vec![made_of("6061-T6"), count(25)],
            ),
            (
                "Material thickness 10 mm ±0.1 mm",
                vec![size(10.0, 0.1, "mm", None)],
            ),
            ("Material certificates required", vec![]),
            (
                "Material: 6061-T6 or 7075-T6",
                vec![asks("more than one material")],
            ),
            ("Material mild steel", vec![made_of("mild steel")]),
            ("Material: 6061-T6.", vec![made_of("6061-T6")]),
            ("Material: .", vec![asks("not given")]),
            // More than one size on a line.
            (
                "Length 100 ±0.1 mm, bore Ø20 ±0.05",
                vec![size(100.0, 0.1, "mm", length), asks("no unit")],
            ),
            (
                "Length 100 ±0.1 mm, Ø20 ±0.05 mm",
                vec![size(100.0, 0.1, "mm", length), size(20.0, 0.05, "mm", bore)],
            ),
            (
                "Length 100 ±0.1 mm; ⌀20 ±0.05",
                vec![size(100.0, 0.1, "mm", length), asks("no unit")],
            ),
            // A tolerance that is not a plain length, and a second one.
            ("Width 20 mm ±1%", vec![asks("not a plain length")]),
            ("Length 100 mm ±0.05 mm/m", vec![asks("not a plain length")]),
            ("Bore 20 mm ±0.5° ", vec![asks("not a plain length")]),
            ("Length 25.4 mm ±0.1/0.2", vec![asks("not a plain length")]),
            (
                "Length 100 ±0.1 mm, +0/-0.05 on bore",
                vec![asks("more than one size")],
            ),
            (
                "Length 100 ±0.1 mm - deburr both ends",
                vec![size(100.0, 0.1, "mm", length)],
            ),
            (
                "Length 100 mm ±0.1 mm +0.2",
                vec![asks("not a plain length")],
            ),
            (
                "Length 100 ±0.1 mm - 2 off",
                vec![size(100.0, 0.1, "mm", length)],
            ),
            (
                "Length 100 ±0.1 mm | black",
                vec![size(100.0, 0.1, "mm", length)],
            ),
            // A radius is not a diameter.
            (
                "Bore radius 10 mm ±0.05 mm",
                vec![asks("the radius of a hole")],
            ),
            ("Bore R10 ±0.05 mm", vec![asks("the radius of a hole")]),
            (
                "Hole radii 3 mm ±0.1 mm",
                vec![asks("the radius of a hole")],
            ),
            (
                "Corner radius 5 mm ±0.1 mm",
                vec![size(5.0, 0.1, "mm", None)],
            ),
            ("General tolerance ±0.1 mm", vec![asks("no size")]),
            ("4 holes Ø6 ±0.1 mm", vec![asks("more than one size")]),
            // Finish.
            (
                "Ra 1.6 μm",
                vec![Ok(RequirementKind::SurfaceFinish {
                    ra_max: mm("1.6 um"),
                })],
            ),
            (
                "Ra 1.6 µm",
                vec![Ok(RequirementKind::SurfaceFinish {
                    ra_max: mm("1.6 um"),
                })],
            ),
            ("Ra 0.8 mm", vec![asks("Is it um?")]),
            // What a list or a reply puts in front.
            ("1. Material: 6061-T6", vec![made_of("6061-T6")]),
            ("2) Bore 20 ±0.05 mm", vec![size(20.0, 0.05, "mm", bore)]),
            ("> > Qty: 25", vec![count(25)]),
            // Nothing about the part.
            ("Phone: 021 555 0199", vec![]),
            ("Level 2, 14 Queen Street, Auckland 1010", vec![]),
            ("On 12 December 2026 at 9:14 am Sam wrote:", vec![]),
            ("Anodise black, deburr all edges", vec![]),
        ] {
            let got = kinds(line);
            let alike = got.len() == expected.len()
                && got.iter().zip(&expected).all(|pair| match pair {
                    (Err(question), Err(words)) => question.contains(words),
                    (got, expected) => got == expected,
                });
            assert!(alike, "{line:?}\n  read {got:?}\n  want {expected:?}");
        }
    }

    /// A normal email: its own lines are read, its signature and what it quotes
    /// raise nothing, and what was not read is handed back.
    #[test]
    fn an_email_asks_only_what_the_part_needs() {
        let email = "Hi team,\n\nCould you please quote the attached bracket?\nWe need 25 off in 6061-T6, anodised black.\nMaterial: 6061-T6\nQty: 25\nLength 1-1/2 in\nBreak all edges and bag parts individually.\n\nRegards,\nJo Smith\nPh 021 555 0199\n14 Queen Street, Auckland 1010\n\nOn 12 December 2026 at 9:14 am Sam wrote:\n> Material: 6061-T6\n> Qty: 50\n";
        let got = kinds(email);
        assert_eq!(got.len(), 3, "{got:?}");
        assert_eq!(got[0], made_of("6061-T6"));
        assert_eq!(
            got[1],
            Err("These lines disagree: \"Qty: 25\", \"> Qty: 50\". Which applies?".to_owned())
        );
        assert!(got[2]
            .as_ref()
            .is_err_and(|asked| asked.contains("no tolerance")));
        let part = PartId::parse("plate").unwrap();
        let unread = read(&part, &Digest::of(b"x"), email.as_bytes())
            .unwrap()
            .unread;
        let lines: Vec<usize> = unread.iter().map(|line| line.line).collect();
        assert_eq!(lines, [1, 3, 4, 8, 10, 11, 12, 13, 15]);
        assert_eq!(
            unread[3].text,
            "Break all edges and bag parts individually."
        );
    }

    /// Each piece of a line quotes the line, so one made of pieces is not cut up.
    #[test]
    fn a_line_of_thousands_of_pieces_is_read_once() {
        let line = "bore 1, ".repeat(5000);
        assert_eq!(kinds(&line).len(), 1);
    }

    /// A line whose numbers cannot be a size is asked about, and the rest is read.
    #[test]
    fn a_line_that_cannot_be_true_does_not_stop_the_others() {
        let got = kinds("Material: 6061-T6\nLength 1 ±2 mm\nQty: 25\n");
        assert_eq!(got.len(), 3, "{got:?}");
        assert_eq!((&got[0], &got[2]), (&made_of("6061-T6"), &count(25)));
        assert!(got[1]
            .as_ref()
            .is_err_and(|asked| asked.contains("not above zero")));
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

        // Set apart by a comma, both are read; run together, one is asked about.
        let ra = Ok(RequirementKind::SurfaceFinish {
            ra_max: mm("1.6 um"),
        });
        let got = kinds("Bore 20 ±0.05 mm, Ra 1.6 um\n");
        assert_eq!(got.len(), 2, "{got:?}");
        assert_eq!(got[0], size(20.0, 0.05, "mm", Some(Measure::Diameter)));
        assert_eq!(got[1], ra);
        let got = kinds("Bore 20 ±0.05 mm Ra 1.6 um\n");
        assert_eq!(got.len(), 2, "{got:?}");
        assert_eq!(got[0], ra);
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

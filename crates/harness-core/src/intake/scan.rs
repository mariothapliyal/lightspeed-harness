//! Numbers, units and words as people type them in a request.

use crate::units::LengthUnit;

/// Words that say what a size is of, or that a line is about the part.
const PART_WORDS: [&str; 46] = [
    "bore",
    "bores",
    "bsp",
    "chamfer",
    "chamfers",
    "counterbore",
    "countersink",
    "csk",
    "deep",
    "depth",
    "depths",
    "dia",
    "diameter",
    "diameters",
    "drill",
    "drilled",
    "fillet",
    "fillets",
    "height",
    "high",
    "hole",
    "holes",
    "length",
    "lengths",
    "long",
    "npt",
    "overall",
    "pocket",
    "pockets",
    "radius",
    "ream",
    "reamed",
    "slot",
    "slots",
    "tap",
    "tapped",
    "thick",
    "thickness",
    "thread",
    "threaded",
    "threads",
    "tolerance",
    "tolerances",
    "unc",
    "unf",
    "wide",
];
/// Words that say which size a number is.
const SIZE_WORDS: [&str; 17] = [
    "bore",
    "deep",
    "depth",
    "depths",
    "dia",
    "diameter",
    "height",
    "high",
    "length",
    "lengths",
    "long",
    "radius",
    "tall",
    "thick",
    "thickness",
    "wide",
    "width",
];
/// Words after which "in" still means inches: "0.5 in deep", not "in both plates".
const AFTER_INCHES: [&str; 24] = [
    "and", "bore", "by", "deep", "depth", "dia", "diameter", "high", "hole", "holes", "id", "long",
    "max", "maximum", "min", "minimum", "od", "or", "overall", "radius", "tall", "thick", "wide",
    "x",
];
const DIAMETER_SIGNS: [char; 3] = ['Ø', '⌀', 'ø'];

pub(super) fn starts_with_digit(text: &str) -> bool {
    text.starts_with(|c: char| c.is_ascii_digit())
}

fn starts_with_number(text: &str) -> bool {
    starts_with_digit(text) || text.strip_prefix('.').is_some_and(starts_with_digit)
}

pub(super) fn has_diameter_sign(text: &str) -> bool {
    text.contains(DIAMETER_SIGNS)
}

pub(super) fn starts_with_diameter_sign(text: &str) -> bool {
    text.starts_with(DIAMETER_SIGNS)
}

/// The words of a text, in lower case.
pub(super) fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_ascii_alphabetic())
        .filter(|word| !word.is_empty())
        .map(str::to_ascii_lowercase)
        .collect()
}

pub(super) fn has_word(text: &str, wanted: &[&str]) -> bool {
    words(text)
        .iter()
        .any(|word| wanted.contains(&word.as_str()))
}

/// Where `word` stands on its own in `lower`; a number may follow it at once.
pub(super) fn find_word(lower: &str, word: &str) -> Option<usize> {
    lower
        .match_indices(word)
        .map(|(index, _)| index)
        .find(|&index| {
            let before = lower[..index].chars().next_back();
            let after = lower[index + word.len()..].chars().next();
            !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphabetic)
        })
}

/// A plain number and what follows it. A comma straight after it with a digit
/// behind may be a decimal point or a separator, so that is no number.
pub(super) fn number(text: &str) -> (Option<f64>, &str) {
    let end = text
        .char_indices()
        .find(|&(index, c)| {
            !(c.is_ascii_digit() || c == '.' || (index == 0 && (c == '+' || c == '-')))
        })
        .map_or(text.len(), |(index, _)| index);
    let rest = &text[end..];
    if rest.strip_prefix(',').is_some_and(starts_with_digit) {
        return (None, rest);
    }
    // "0.5." ends a sentence.
    let digits = text[..end].trim_end_matches('.');
    (digits.parse().ok().filter(|v: &f64| v.is_finite()), rest)
}

/// A number that may be a workshop fraction: `1/2`, `2-1/2` or `2 1/2`.
pub(super) fn number_or_fraction(text: &str) -> (Option<f64>, &str) {
    let (Some(first), rest) = number(text) else {
        return number(text);
    };
    if !starts_with_digit(text) || first.fract() != 0.0 {
        return (Some(first), rest);
    }
    if rest.starts_with('/') {
        return fraction(text).map_or((None, rest), |(value, rest)| (Some(value), rest));
    }
    let part = rest.strip_prefix('-').unwrap_or_else(|| rest.trim_start());
    match fraction(part) {
        Some((value, rest)) => (Some(first + value), rest),
        None => (Some(first), rest),
    }
}

/// `n/d` below one, where d halves an inch down to 1/64, and nothing divides it again.
fn fraction(text: &str) -> Option<(f64, &str)> {
    let (over, rest) = number(text);
    let (under, rest) = number(rest.strip_prefix('/')?);
    let (over, under) = (over?, under?);
    let halves = [2.0, 4.0, 8.0, 16.0, 32.0, 64.0].contains(&under);
    (halves && over.fract() == 0.0 && over > 0.0 && over < under && !rest.starts_with('/'))
        .then_some((over / under, rest))
}

pub(super) fn unit_word(text: &str) -> &str {
    let text = text.trim_start();
    let end = text
        .char_indices()
        .find(|&(_, c)| !(c.is_alphabetic() || matches!(c, '"' | '″' | '”')))
        .map_or(text.len(), |(index, _)| index);
    &text[..end]
}

/// The length unit a text starts with, and what follows it. "in" is a unit
/// only where a sentence would not go on from it.
pub(super) fn unit(text: &str) -> Option<(LengthUnit, &str)> {
    let word = unit_word(text);
    let rest = &text.trim_start()[word.len()..];
    let unit = LengthUnit::parse(word).ok()?;
    let next = unit_word(rest).to_ascii_lowercase();
    let goes_on = word == "in" && !next.is_empty() && !AFTER_INCHES.contains(&next.as_str());
    (!goes_on).then_some((unit, rest))
}

/// Every place a number starts in a text.
fn numbers(text: &str) -> impl Iterator<Item = &str> {
    let mut previous = ' ';
    text.char_indices().filter_map(move |(index, c)| {
        let here = &text[index..];
        let starts = starts_with_number(here) && !(previous.is_ascii_digit() || previous == '.');
        previous = c;
        starts.then_some(here)
    })
}

/// Whether a text gives a size with its unit, such as "25 mm".
fn has_size(text: &str) -> bool {
    numbers(text).any(|here| {
        let (value, rest) = number_or_fraction(here);
        value.is_some() && unit(rest).is_some()
    })
}

fn has_tolerance(text: &str) -> bool {
    text.contains('±') && text.contains(|c: char| c.is_ascii_digit()) || has_deviations(text)
}

/// Whether a text gives an upper and a lower deviation: "+0/-0.05".
fn has_deviations(text: &str) -> bool {
    text.match_indices(['+', '-']).any(|(at, _)| {
        let (value, rest) = number(&text[at..]);
        let other = rest.trim_start().strip_prefix('/').map(str::trim_start);
        !text[..at].ends_with(char::is_alphanumeric)
            && value.is_some()
            && other.is_some_and(|other| {
                starts_with_number(other.strip_prefix(['+', '-']).unwrap_or(other))
            })
    })
}

/// What follows a tolerance and makes it something else than a length: "%",
/// "/m", "°" or a second figure. A word, a bracket, a stop or a dash goes on
/// to something new.
pub(super) fn after_a_tolerance(text: &str) -> Option<&str> {
    let text = text.trim_start();
    let next = text.chars().next()?;
    let goes_on = match next {
        '+' | '-' => !starts_with_number(&text[1..]),
        '"' | '″' | '”' | ',' | ';' | ':' | '.' | '(' | ')' | '[' | ']' | '|' | '*' | '&' | '–' => {
            true
        }
        _ => next.is_alphabetic(),
    };
    (!goes_on).then(|| text.split_whitespace().next().unwrap_or(text))
}

/// Whether a text says that its size is a radius: "radius" as a word, or the
/// `R` of "R10" right before the number at `size`.
pub(super) fn says_radius(text: &str, size: usize) -> bool {
    let before = text[..size].trim_end();
    has_word(text, &["radius", "radii"])
        || before
            .strip_suffix(['R', 'r'])
            .is_some_and(|before| !before.ends_with(char::is_alphanumeric))
}

/// Whether a line with a number in it says anything about a part: a unit, a
/// tolerance or a word of the trade. An address or a telephone number does not.
pub(super) fn concerns_a_part(text: &str) -> bool {
    has_size(text) || has_tolerance(text) || has_diameter_sign(text) || has_word(text, &PART_WORDS)
}

/// Whether what is left of a line, once one size is read from it, gives
/// another: "or 25", "25 mm", "Ø20", "±0.1" or "12 deep". "(see Detail 2)" does not.
pub(super) fn names_a_size(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let offers_another = lower.match_indices("or").any(|(at, _)| {
        !lower[..at].ends_with(char::is_alphanumeric)
            && starts_with_number(lower[at + 2..].trim_start())
    });
    let after_a_sign = text
        .split(DIAMETER_SIGNS)
        .skip(1)
        .any(|rest| starts_with_number(rest.trim_start()));
    let beside_a_word = numbers(&lower).any(|here| {
        let (_, rest) = number(here);
        let next = unit_word(rest);
        let before = &lower[..lower.len() - here.len()];
        let before = before.trim_end_matches([' ', ':', '=']);
        let last = before
            .rsplit(|c: char| !c.is_ascii_alphabetic())
            .next()
            .unwrap_or_default();
        SIZE_WORDS.contains(&next) || SIZE_WORDS.contains(&last)
    });
    offers_another || after_a_sign || beside_a_word || has_size(text) || has_tolerance(text)
}

//! Plain sentences for the engine's stop texts.
//!
//! The engine stores why a run stopped as its own error text, which names
//! Rust types and debug numbers. The engine's source is hashed into its
//! revision, so the hub turns the texts it knows into a sentence a person
//! reads here, and keeps the engine's words beside it. A text it does not
//! know is shown as the engine wrote it.

/// One axis outside its travel, as the engine's text gives it.
#[derive(Debug, PartialEq)]
struct Violation {
    axis: String,
    position: f64,
    min: f64,
    max: f64,
    margin: f64,
}

/// A number as people read it: up to three decimals, a true minus sign.
fn number(value: f64) -> String {
    let mut text = format!("{:.3}", value.abs());
    while text.contains('.') && (text.ends_with('0') || text.ends_with('.')) {
        text.pop();
    }
    if value < 0.0 && text != "0" {
        format!("\u{2212}{text}")
    } else {
        text
    }
}

/// The text after `key` up to the first of `ends`.
fn field<'a>(text: &'a str, key: &str, ends: &[char]) -> Option<(&'a str, &'a str)> {
    let rest = &text[text.find(key)? + key.len()..];
    let end = rest.find(ends)?;
    Some((&rest[..end], &rest[end..]))
}

fn value(text: &str, key: &str) -> Option<(f64, String)> {
    let (raw, rest) = field(text, key, &[',', ' ', '}', ')'])?;
    let parsed: f64 = raw.trim().parse().ok()?;
    parsed.is_finite().then(|| (parsed, rest.to_owned()))
}

fn violations(list: &str) -> Option<Vec<Violation>> {
    let mut found = Vec::new();
    let mut rest = list;
    while let Some(at) = rest.find("LimitViolation {") {
        rest = &rest[at + "LimitViolation {".len()..];
        let (axis, after) = field(rest, "axis: \"", &['"'])?;
        let (position, after) = value(after, "position: ")?;
        let (min, after) = value(&after, "min: ")?;
        let (max, after) = value(&after, "max: ")?;
        let (margin, _) = value(&after, "margin: ")?;
        found.push(Violation {
            axis: axis.to_owned(),
            position,
            min,
            max,
            margin,
        });
    }
    Some(found)
}

/// Linear axes are in millimetres, rotary axes in degrees.
fn unit(axis: &str) -> &'static str {
    if matches!(axis, "A" | "B" | "C") {
        "°"
    } else {
        " mm"
    }
}

/// A small distance with enough decimals to be more than nothing: up to
/// twelve, then "less than" the smallest of those.
fn small(value: f64) -> String {
    for decimals in 3..=12 {
        let text = format!("{:.*}", decimals, value.abs());
        if !text.trim_end_matches(['0', '.']).is_empty() {
            return text.trim_end_matches('0').trim_end_matches('.').to_owned();
        }
    }
    "less than 0.000000000001".to_owned()
}

fn violation_text(v: &Violation) -> String {
    let unit = unit(&v.axis);
    // The end of the travel the tool passed, as the engine checks it: kept
    // the margin inside each end.
    let (low, high) = (v.min + v.margin, v.max - v.margin);
    let (end, past) = if v.position > high {
        (high, v.position - high)
    } else {
        (low, low - v.position)
    };
    let mut text = if number(v.position) == number(end) && past > 0.0 {
        // Rounded, the position would read as the end it passed: say by how much.
        format!(
            "the tool would go {past}{unit} past the machine's {axis} travel of {min} to {max}{unit}",
            axis = v.axis,
            past = small(past),
            min = number(v.min),
            max = number(v.max),
        )
    } else {
        format!(
            "the tool would be at {axis} {position}{unit}, outside the machine's {axis} travel of {min} to {max}{unit}",
            axis = v.axis,
            position = number(v.position),
            min = number(v.min),
            max = number(v.max),
        )
    };
    if v.margin > 0.0 {
        text.push_str(&format!(
            " (kept {margin}{unit} inside each end)",
            margin = number(v.margin)
        ));
    }
    text
}

/// The plain sentence for an engine stop text, or None when the text is not
/// one this knows.
pub fn stopped_text(error: &str) -> Option<String> {
    let rest = error.strip_prefix("operation \"")?;
    let (operation, rest) = rest.split_once("\" kinematic failure: target pose (")?;
    let (pose, list) = rest.split_once(") is unreachable; travel violations: [")?;
    let found = violations(list)?;
    if found.is_empty() {
        let (tip, _) = field(pose, "tip=Vec3(", &[')'])?;
        let tip: Vec<f64> = tip
            .split(',')
            .map(|n| n.trim().parse::<f64>())
            .collect::<std::result::Result<_, _>>()
            .ok()?;
        let [x, y, z] = tip.as_slice() else {
            return None;
        };
        return Some(format!(
            "Operation {operation} cannot be planned: the machine cannot put the tool tip at X {} Y {} Z {} mm in part coordinates with the tool axis the job asks for. Check the work offset and the tool axis.",
            number(*x),
            number(*y),
            number(*z)
        ));
    }
    let reasons: Vec<String> = found.iter().map(violation_text).collect();
    Some(format!(
        "Operation {operation} cannot be planned: {}. Move the work offset or shrink the cut.",
        reasons.join("; and ")
    ))
}

/// What a person reads for a stop: the plain sentence, or the engine's own
/// text when it is not one this knows.
pub fn shown(error: &str) -> String {
    stopped_text(error).unwrap_or_else(|| error.to_owned())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn a_move_past_the_x_travel_reads_as_a_sentence() {
        let engine = r#"operation "op1-face" kinematic failure: target pose (tip=Vec3(-6.0, 0.0, 35.0), axis=Vec3(0.0, 0.0, 1.0)) is unreachable; travel violations: [LimitViolation { axis: "X", position: -6.0, travel: Travel { min: 0.0, max: 400.0, margin: 0.0 } }]"#;
        assert_eq!(
            stopped_text(engine).unwrap(),
            "Operation op1-face cannot be planned: the tool would be at X \u{2212}6 mm, outside the machine's X travel of 0 to 400 mm. Move the work offset or shrink the cut."
        );
    }

    #[test]
    fn several_axes_a_margin_and_a_rotary_axis_are_each_named() {
        let engine = r#"operation "op2" kinematic failure: target pose (tip=Vec3(1.0, 2.0, 3.0), axis=Vec3(0.0, 0.0, 1.0)) is unreachable; travel violations: [LimitViolation { axis: "Z", position: 410.25, travel: Travel { min: 0.0, max: 400.0, margin: 1.5 } }, LimitViolation { axis: "B", position: -95.0, travel: Travel { min: -90.0, max: 90.0, margin: 0.0 } }]"#;
        assert_eq!(
            stopped_text(engine).unwrap(),
            "Operation op2 cannot be planned: the tool would be at Z 410.25 mm, outside the machine's Z travel of 0 to 400 mm (kept 1.5 mm inside each end); and the tool would be at B \u{2212}95°, outside the machine's B travel of \u{2212}90 to 90°. Move the work offset or shrink the cut."
        );
    }

    #[test]
    fn a_tiny_overshoot_says_how_far_past_the_travel_it_goes() {
        let engine = r#"operation "op1-face" kinematic failure: target pose (tip=Vec3(400.0000004, 0.0, 35.0), axis=Vec3(0.0, 0.0, 1.0)) is unreachable; travel violations: [LimitViolation { axis: "X", position: 400.0000004, travel: Travel { min: 0.0, max: 400.0, margin: 0.0 } }]"#;
        assert_eq!(
            stopped_text(engine).unwrap(),
            "Operation op1-face cannot be planned: the tool would go 0.0000004 mm past the machine's X travel of 0 to 400 mm. Move the work offset or shrink the cut."
        );
        // Below the low end, and inside a margin.
        let engine = r#"operation "op2" kinematic failure: target pose (tip=Vec3(1.0, 2.0, 3.0), axis=Vec3(0.0, 0.0, 1.0)) is unreachable; travel violations: [LimitViolation { axis: "Y", position: 1.49999, travel: Travel { min: 0.0, max: 300.0, margin: 1.5 } }]"#;
        assert_eq!(
            stopped_text(engine).unwrap(),
            "Operation op2 cannot be planned: the tool would go 0.00001 mm past the machine's Y travel of 0 to 300 mm (kept 1.5 mm inside each end). Move the work offset or shrink the cut."
        );
        assert_eq!(small(1e-15), "less than 0.000000000001");
        assert_eq!(small(0.0042), "0.004");
    }

    #[test]
    fn an_unreachable_pose_with_no_travel_named_gives_the_tip() {
        let engine = r#"operation "op3" kinematic failure: target pose (tip=Vec3(1.5, -2.0, 0.0), axis=Vec3(1.0, 0.0, 0.0)) is unreachable; travel violations: []"#;
        assert!(stopped_text(engine)
            .unwrap()
            .contains("cannot put the tool tip at X 1.5 Y \u{2212}2 Z 0 mm"));
    }

    #[test]
    fn a_text_this_does_not_know_is_left_to_the_engine() {
        assert_eq!(stopped_text("operation \"op1\" generated zero moves"), None);
        assert_eq!(stopped_text("manifest: bad"), None);
        assert_eq!(
            stopped_text(
                r#"operation "op1" kinematic failure: target pose (tip=Vec3(1.0, 2.0, 3.0), axis=Vec3(0.0, 0.0, 1.0)) is unreachable; travel violations: [LimitViolation { axis: "X", position: nope }]"#
            ),
            None
        );
    }
}

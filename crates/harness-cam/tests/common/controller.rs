//! A small mill control for tests. It turns program text into axis positions
//! as a control does: the work coordinate register, plus the word, plus the
//! tool length offset in force. It uses nothing from the crate under test, so
//! a fault the post and the reader share still shows here.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;

/// What a control does with the tool length offset at a `G53` move.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AtG53 {
    /// It stays in force.
    Keeps,
    /// It is cancelled until the next `H` word.
    CancelsUntilH,
    /// It is cancelled, and comes back at the next block by itself.
    CancelsForOneBlock,
}

/// How one control differs from another where the program must not care.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Control {
    pub at_g53: AtG53,
    /// Whether `G43` or `G49` on a block with no Z word moves Z at once by
    /// the change in the offset.
    pub bare_offset_moves_z: bool,
    /// Whether `M06` cancels the offset.
    pub change_cancels: bool,
}

pub fn every_control() -> Vec<Control> {
    let mut out = Vec::new();
    for at_g53 in [
        AtG53::Keeps,
        AtG53::CancelsUntilH,
        AtG53::CancelsForOneBlock,
    ] {
        for bare_offset_moves_z in [false, true] {
            for change_cancels in [false, true] {
                out.push(Control {
                    at_g53,
                    bare_offset_moves_z,
                    change_cancels,
                });
            }
        }
    }
    out
}

/// What the operator sets: the work coordinate register by axis, and the
/// length offset of each H number.
#[derive(Clone, Debug)]
pub struct Registers {
    pub work: [f64; 3],
    pub length: BTreeMap<u32, f64>,
}

/// One block that moved an axis.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub line: String,
    /// The operation named by the last `(OP: …)` comment. A control does not
    /// read it; the tests use it to know which declaration a block answers to.
    pub op: String,
    pub tool: u32,
    /// The work coordinate code in force.
    pub work: String,
    /// The spindle speed, or none while it stands still.
    pub spindle: Option<f64>,
    /// `G53`: a machine position.
    pub machine_move: bool,
    pub rapid: bool,
    pub feed: f64,
    /// X, Y and Z positions of the axes before and after. An axis no block
    /// has moved yet is not a number.
    pub from: [f64; 3],
    pub to: [f64; 3],
}

fn words(line: &str) -> Vec<(char, f64)> {
    let mut out: Vec<(char, String)> = Vec::new();
    for c in line.chars().filter(|c| !c.is_whitespace()) {
        if c.is_ascii_alphabetic() {
            out.push((c, String::new()));
        } else {
            out.last_mut().unwrap().1.push(c);
        }
    }
    out.into_iter()
        .map(|(letter, number)| (letter, number.parse().unwrap()))
        .collect()
}

/// Runs `text`. `start_offset` is the length offset an earlier program left on.
pub fn run(text: &str, registers: &Registers, control: Control, start_offset: f64) -> Vec<Step> {
    let mut at = [f64::NAN; 3];
    let mut offset = start_offset;
    // The offset that comes back at the next block.
    let mut returning: Option<f64> = None;
    let (mut tool, mut staged) = (0, 0);
    let (mut rapid, mut feed) = (true, f64::NAN);
    let (mut speed, mut turning) = (0.0, false);
    let (mut op, mut work) = (String::new(), String::new());
    let mut steps = Vec::new();
    for line in text.lines().map(str::trim) {
        if let Some(name) = line.strip_prefix("(OP: ") {
            op = name.trim_end_matches(')').to_owned();
        }
        if line.is_empty() || line.starts_with('(') || line == "%" {
            continue;
        }
        let words = words(line);
        let get = |letter: char| words.iter().find(|w| w.0 == letter).map(|w| w.1);
        let has = |letter: char, n: f64| words.contains(&(letter, n));
        let from = at;
        let old_offset = offset;
        let machine_move = has('G', 53.0);
        if let Some(back) = returning.take() {
            offset = back;
        }
        if let Some(t) = get('T') {
            staged = t as u32;
        }
        if has('M', 6.0) {
            tool = staged;
            if control.change_cancels {
                offset = 0.0;
            }
            // The change leaves the spindle anywhere above; X and Y unknown.
            at = [f64::NAN; 3];
            continue;
        }
        if has('G', 0.0) {
            rapid = true;
        }
        if has('G', 1.0) {
            rapid = false;
        }
        if let Some(f) = get('F') {
            feed = f;
        }
        if let Some(s) = get('S') {
            speed = s;
        }
        if has('M', 3.0) || has('M', 5.0) {
            turning = has('M', 3.0);
        }
        if let Some((_, code)) = words
            .iter()
            .find(|(letter, n)| *letter == 'G' && (54.0..=59.0).contains(n))
        {
            work = format!("G{code}");
        }
        if has('G', 49.0) {
            offset = 0.0;
        }
        if has('G', 43.0) {
            offset = registers.length[&(get('H').unwrap() as u32)];
        }
        let commanded = get('Z').is_some();
        if machine_move {
            at[2] = get('Z').unwrap();
            if !has('G', 49.0) {
                match control.at_g53 {
                    AtG53::Keeps => {}
                    AtG53::CancelsUntilH => offset = 0.0,
                    AtG53::CancelsForOneBlock => returning = Some(std::mem::take(&mut offset)),
                }
            }
        } else {
            for (i, letter) in ['X', 'Y', 'Z'].into_iter().enumerate() {
                if let Some(word) = get(letter) {
                    let length = if i == 2 { offset } else { 0.0 };
                    at[i] = registers.work[i] + word + length;
                }
            }
            let bare = has('G', 43.0) || has('G', 49.0);
            let comes_back = control.at_g53 == AtG53::CancelsForOneBlock;
            if !commanded && ((bare && control.bare_offset_moves_z) || comes_back) {
                at[2] += offset - old_offset;
            }
        }
        if at
            .iter()
            .zip(&from)
            .any(|(a, b)| a.to_bits() != b.to_bits())
        {
            steps.push(Step {
                line: line.to_owned(),
                op: op.clone(),
                tool,
                work: work.clone(),
                spindle: turning.then_some(speed),
                machine_move,
                rapid,
                feed,
                from,
                to: at,
            });
        }
    }
    steps
}

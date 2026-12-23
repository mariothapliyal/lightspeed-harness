//! The program for one qualification step (`docs/decisions/0008`).
//!
//! A machine is trusted only after a dry run and a test cut, and both need
//! the program that the release gate holds back until they are done. So a
//! named person may take the approved program for the next of those two
//! steps, marked for that step only. It is not a release.
//!
//! The marked file is the approved program with comment lines added, and
//! nothing else: [`unmark`] gives the approved text back byte for byte, so
//! its digest shows that no move was changed.

use serde_json::{json, Value};

use super::records::PipelineResult;
use crate::ids::{ActorId, Digest, TenantId};
use crate::study::rfc3339;

/// What a named person does by this export, in the words of the refusal.
pub const EXPORT_FOR_QUALIFICATION: &str = "save a program for a qualification step";

/// What the program for `step` is for, in capitals for a control's screen.
/// None for a step that runs no program: step 1 is done in software, and
/// step 4 measures the part cut in step 3.
fn marks(step: u8) -> Option<[&'static str; 4]> {
    match step {
        2 => Some([
            "(QUALIFICATION STEP 2 ONLY: DRY RUN)",
            "(NO STOCK IN THE MACHINE)",
            "(NOT RELEASED FOR CUTTING PARTS)",
            "(STAY AT THE MACHINE WHILE IT RUNS)",
        ]),
        3 => Some([
            "(QUALIFICATION STEP 3 ONLY: TEST CUT)",
            "(SOFT TEST MATERIAL ONLY)",
            "(NOT RELEASED FOR CUTTING PARTS)",
            "(STAY AT THE MACHINE WHILE IT RUNS)",
        ]),
        _ => None,
    }
}

/// Whether a program is run for `step`.
pub fn runs_program(step: u8) -> bool {
    marks(step).is_some()
}

/// What every page of the setup sheet says for `step`.
pub fn purpose(step: u8) -> &'static str {
    match step {
        2 => "Qualification step 2 only: dry run, no stock in the machine. Not released",
        _ => "Qualification step 3 only: test cut in soft material. Not released",
    }
}

/// The first check at the machine for `step`.
fn at_the_machine(step: u8) -> &'static str {
    match step {
        2 => "Dry run: take the stock out of the machine before you start. Stay at the machine, ready to stop it.",
        _ => "Test cut: load soft test material of the stock size on this sheet, not the job's material. Stay at the machine, ready to stop it.",
    }
}

/// `text` with the marks of `step` before its first comment: after the `%`
/// line, or at the top of a program that has none. None for a step that
/// runs no program.
pub fn mark(text: &str, step: u8) -> Option<String> {
    let block = marks(step)?.map(|line| format!("{line}\n")).concat();
    let (start, rest) = split_start(text);
    Some(format!("{start}{block}{rest}"))
}

/// The program `marked` was made from, when it holds exactly the marks of `step`.
pub fn unmark(marked: &str, step: u8) -> Option<String> {
    let block = marks(step)?.map(|line| format!("{line}\n")).concat();
    let (start, rest) = split_start(marked);
    Some(format!("{start}{}", rest.strip_prefix(&block)?))
}

fn split_start(text: &str) -> (&str, &str) {
    text.split_at(if text.starts_with("%\n") { 2 } else { 0 })
}

/// What a setup sheet says of the export it was made for.
pub struct StepHeader {
    pub step: u8,
    /// The marked file's digest, which is not the approved program's.
    pub file: Digest,
    pub at_ms: u64,
    pub by: ActorId,
    pub shop: TenantId,
}

impl StepHeader {
    pub(super) fn text(&self) -> &'static str {
        purpose(self.step)
    }

    pub(super) fn check(&self) -> &'static str {
        at_the_machine(self.step)
    }

    pub(super) fn value(&self) -> Value {
        json!({
            "step": self.step,
            "file": self.file,
            "at_ms": self.at_ms,
            "at": rfc3339(self.at_ms),
            "by": self.by,
            "shop": self.shop,
        })
    }
}

/// Why a step that runs a program cannot be recorded yet: nothing was
/// exported for it from this result, so it cannot have been run.
pub fn not_exported(step: u8, content: &PipelineResult) -> String {
    format!(
        "step {step} is run from the program, and no program was saved for step {step} from this result of job {}. Save it with job.qualification_export, run it at the machine, then record the step",
        content.job
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_marked_program_gives_back_the_program_it_was_made_from() {
        for text in ["%\n(LIGHTSPEED)\nG21\nM30\n%\n", "G21\nM30\n"] {
            for step in [2, 3] {
                let marked = mark(text, step).unwrap();
                assert_ne!(marked, text);
                assert!(marked.contains(&format!("QUALIFICATION STEP {step} ONLY")));
                assert_eq!(unmark(&marked, step).as_deref(), Some(text));
                // Another step's file, or one with no marks, is not this step's.
                assert_eq!(unmark(&marked, 5 - step), None);
                assert_eq!(unmark(text, step), None);
            }
        }
        assert!(mark("%\nM30\n%\n", 2)
            .unwrap()
            .starts_with("%\n(QUALIFICATION"));
        for step in [0, 1, 4, 5] {
            assert_eq!(mark("M30\n", step), None);
        }
    }
}

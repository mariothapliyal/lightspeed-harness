//! Which rules an event is held to: those for a new command, or those for an
//! event already in the log.
//!
//! The hub checks a new command against every rule before it writes. Replay
//! reads what happened, so it checks again only what keeps the state whole:
//! the chain, ids that are hashes, references, the order of each record's
//! life, and the named-person, autonomy and time rules the product pages say
//! are checked on replay. Size and text limits are checked only when a command
//! arrives, so tightening one never makes an existing log unreadable.
//!
//! The checks are shared code, so the rules in force are set for the thread
//! while a replay runs (see [`under`]). Outside it, every rule holds.

use std::cell::Cell;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Rules {
    /// A new command, checked in the hub before anything is written.
    Admission,
    /// An event read back from the log.
    Replay,
}

thread_local! {
    static IN_FORCE: Cell<Rules> = const { Cell::new(Rules::Admission) };
}

/// Puts the previous rules back when dropped, also if the check failed.
struct Restore(Rules);

impl Drop for Restore {
    fn drop(&mut self) {
        IN_FORCE.with(|rules| rules.set(self.0));
    }
}

/// Runs `check` with `rules` in force on this thread.
pub(crate) fn under<T>(rules: Rules, check: impl FnOnce() -> T) -> T {
    let _restore = Restore(IN_FORCE.with(|in_force| in_force.replace(rules)));
    check()
}

/// Whether a new command is being checked: false while replaying.
pub(crate) fn admitting() -> bool {
    IN_FORCE.with(Cell::get) == Rules::Admission
}

/// How many rule numbers later than this one's the build being tried is: a
/// test stands in for a later build with [`in_a_later_build`]. Always 0
/// outside this crate's own tests.
pub(crate) fn later() -> u32 {
    #[cfg(test)]
    return LATER.with(Cell::get);
    #[cfg(not(test))]
    0
}

#[cfg(test)]
thread_local! {
    static LATER: Cell<u32> = const { Cell::new(0) };
}

/// Runs `check` as a build whose gate and assembly rules have the next number.
#[cfg(test)]
pub(crate) fn in_a_later_build<T>(check: impl FnOnce() -> T) -> T {
    LATER.with(|later| later.set(1));
    let done = check();
    LATER.with(|later| later.set(0));
    done
}

/// Whether `count` is over the size limit `max`. A size limit is checked
/// only when a command arrives, so this is false on replay.
pub(crate) fn over(count: usize, max: usize) -> bool {
    admitting() && count > max
}

/// Whether `text` breaks the text rules: blank, or longer than `max` bytes.
/// Checked only when a command arrives, so this is false on replay.
pub(crate) fn bad_text(text: &str, max: usize) -> bool {
    admitting() && (text.trim().is_empty() || text.len() > max)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replay_rules_hold_only_inside_and_are_put_back_after_a_failure() {
        assert!(over(3, 2));
        let inside: Result<(), ()> = under(Rules::Replay, || {
            assert!(!over(3, 2));
            assert!(!bad_text("", 4));
            assert!(under(Rules::Admission, || over(3, 2)));
            assert!(!admitting());
            Err(())
        });
        assert!(inside.is_err());
        assert!(admitting());
        assert!(over(3, 2) && !over(2, 2));
        assert!(bad_text(" ", 4) && bad_text("words", 4) && !bad_text("word", 4));
    }
}

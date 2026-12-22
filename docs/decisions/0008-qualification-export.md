---
title: "0008: A program for a qualification step, and taking an approval back"
status: Proposed
last_updated_utc: "2026-12-22"
---

# 0008: A program for a qualification step, and taking an approval back

**Raised:** 2026-12-22, finding 8 of the December 2026 review of jobs.
**Approved:** not yet.

Two questions. Neither is built.

## Decision

**1. How does the first program for a machine leave?** Recommended: a qualification export, a command of its own beside `job.export`.

- It gives the program for qualification step 2, 3 or 4 of a machine, and only for the next step: the steps before it must be recorded.
- Everything else about the release gate stays the same. Every other check and condition must pass, including a named person's approval.
- Only a named person may run it.
- The program's header and the setup sheet say on every page what the file is for: "Qualification step 2 only: dry run, no stock in the machine".
- It is recorded as its own event. It is not a release, and the job does not read as released.
- Recording steps 2 to 4 must then name the qualification export they were run from.

**2. Can a named person take an approval back?** Recommended: yes, with a command that records who took it back and why. It closes the gate for that manifest and program until someone approves again. It changes no release already made; it adds a line to that job's page saying the approval behind the release was taken back, and when.

**Until Mario decides**, what happens today holds:

- Export needs all four qualification steps recorded, and no other command gives a program. Steps 2 to 4 are a dry run at the machine, a test cut and its measurement ([page 06](../06-cam-and-verification.md#qualifying-a-machine-and-post)), and each needs the program. So the first job on a machine can be released only if someone records steps that cannot have happened. Until then, a qualification step should not be recorded for real work ([page 21, decision 3](../21-jobs-and-setup-sheets.md#decisions-for-mario)).
- An approval cannot be taken back. It stops counting by itself when something it rests on changes, or when its maker is taken out of the sourcing policy ([when an approval counts](../21-jobs-and-setup-sheets.md#when-an-approval-counts)).

## Why

Run on the real engine through `lsh`, at commit `cbf228b`. With step 1 recorded, `lsh job export` was refused ("1 of 4", "step 2 is next") and `lsh get-artifact` of the program said it was not found. Steps 2 to 4 were then accepted with evidence files that held only their number, while no program had ever been exported. Export then succeeded.

So the rule meant to prove a machine makes the first person to use it write down something false. Evidence recorded that way is worth nothing later, and nothing in the log tells it from real evidence.

An approval can be given by mistake, or before the person learns something the hub cannot see, such as a crack in a fixture. Today the only ways to stop that program are to change a record of the part or to take the person out of the policy. Neither says what happened.

## Considered

For the first question:

- **Keep the rule and accept the attestation.** Nothing to build. It keeps asking for false records.
- **Need only step 1 before the first release.** Simple, but the program then leaves as a full release, and nothing says that it was only for a dry run.
- **Let `job.export` take a flag.** Fewer commands, but one forgotten or added flag would be the difference between a dry run and a released program. A separate command and a separate event keep the two apart in the log.

For the second question:

- **No withdrawal.** What is built now. A mistake is put right only indirectly.
- **Withdrawal also cancels releases.** The program may already be on a machine, so the log would say something the hub cannot make true. The page should say what is known instead.

## Consequences

- If the first is approved: one new command, one new event, wording in the program's header (so a new post revision and engine revision), a mark on the setup sheet, and a rule that steps 2 to 4 name an export. Steps already recorded name none, so they need a rule of their own: keep counting, or be recorded again.
- If the second is approved: one new command and event, and the gate and the job's page show it.
- Both go through the same named-person check and signature as approval ([0004](0004-named-person-identity.md)).

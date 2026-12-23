# Changelog

What changed for people and agents that use the harness. Each pull request adds a line under Unreleased; a release moves those lines under its version and date.

## Unreleased

### Quotes and orders

- Physics pricing charges each hole once, and an expedite price multiplies the whole job, material included. Before, a hole was charged by the minute and again by its drilling, and material was left out of the multiplier. Quotes already given keep their price.
- Expedite orders wait for the expedite orders before them. Before, five rush orders on one machine were all promised the same day.
- When rush work goes ahead of a standard order and leaves it past its promised date, the shop is told: on confirming the expedite order, in `lsh order queue` and in `lsh order inbox`. The promise itself is not changed.
- A price book can state the shop's clock (`utc_offset_minutes`), so a promised date is a weekday where the shop is. A quote covers at most 1,000,000 parts and 2,600 working days.
- A part that states a thread, a surface finish or a note can be quoted once staff confirm it. The quote names each requirement that was not checked, and does not price it. It also names each dimension the model is drawn to, and says that holding its tolerance is not priced; before, a tolerance of 0.002 mm cost nothing and was not mentioned. A requirement that is not met, not confirmed, or a diameter not tied to a hole still stops the quote, and the refusal says which. `quote.submit` now takes such a part too.
- A wrong requirement can be taken back: `lsh withdraw-requirement`, and the gateway tool `requirement.withdraw` for one nobody has confirmed. Before, one mistaken quantity made a part impossible to quote for good.
- A quote is void once the part's requirements or questions change, or a cross-check finds that its files disagree, and `quote.get` says why it is void. Before, a tolerance added after the price was ordered at the old price.
- A quote promises working days from the day it is confirmed, so it can be ordered for as long as it is valid. Before, any quote with a lead time was refused after the next midnight UTC, which is 1 pm in New Zealand. Only a backlog that has grown past the quoted days stops it, and `quote.get` and `order.intent` now say so before you confirm.
- `quote.submit` for the same file at another quantity or tier keeps the quotes already given. When a changed file does void quotes, or stop an order waiting for approval, the reply names them.
- A spending mandate can limit the total an agent confirms over a period (`max_total_ex_gst_cents` with `total_period_days`) and how many orders are open at once (`max_open_orders`). `mandate.get` shows what is spent and what remains, and a mandate with no total says so. Before, a limit of $50 an order had no other limit.
- A quote is ordered once. A second order of it names the first and is refused, unless the caller says it is a repeat (`repeat`, or `lsh order intent --repeat`).
- An order whose production has started cannot be cancelled by the customer or sent back to scheduled, and a cancelled order always says who cancelled it and why.
- `order.list` with a status and a cursor also returns the orders that left that status (`changed_elsewhere`).
- An order that asked for an inspection report or full traceability is not dispatched until an evidence file is recorded at the quality check or at dispatch, or staff give a reason the customer reads (`lsh order advance --without-evidence`). Full traceability also needs the released result of the job that made the parts. The customer's own model is not evidence. `order.get` tells the customer what was sent and what is missing. The shop queue shows what each order asked for.
- The job drafted from an order places the stock round the model as it was drawn, names the machine and a matching stock record, and drafts only holes that open upward; the others are named as needing another setup. Before, the hole of a plate drawn about its centre was drafted 21 mm out, and a hole in the underside was drafted right through from the top.
- An order carries the part's requirements and answered questions into the shop. The release gate waits until a person in the shop confirms each requirement.
- `lsh order inbox` lists what waits for a person across every customer: open handoff requests and orders to confirm. It names a customer whose log cannot be read and still lists the rest. A request repeated after it was resolved is asked again; before, it reached nobody.
- The manufacturability check looks at inside corners: a pocket corner that no declared tool is narrow and long enough to cut stops the quote, with the smallest radius that works. Before, a square pocket was quoted with nothing said. Every check and quote now lists the shapes that are not looked at.
- Advice on a part the shop cannot make now works when followed: a through-hole is offered only where tools reach through the part, a part that fits once turned is told to turn before it is told to shrink, a through hole nothing reaches along gets a greatest thickness, and a hole too deep is cut back only to the longest tool that fits.
- The email reader asks where it guessed. It reads `2-1/2 in`, `M6 x 0.75`, `1,000 pcs` and both ways of typing µ. It asks about a decimal comma, "in both plates", "5k", a clearance hole for M6, a second size on a line, a tolerance in percent, a radius given for a hole, and lines that disagree on the material or quantity. One line it cannot take no longer refuses the whole email, an address or telephone number no longer blocks the quote, and `read-intake` lists the lines it did not read.
- A quote, a capability read or a confirmation visits only the customers with work in the shop's queue, not every tenant ever made, and a trial sign-up no longer opens every other trial's credential.

### Machining

- A named person can take an approval back, with a reason: `lsh job withdraw-approval`, or "Take back approval" on the Mac app's Gate tab. The program cannot be exported until someone approves it again. A release already made stays on record, with a warning beside it and on its setup sheet, and the answer lists every file of that program that has already left the hub. Before, an approval given by mistake could not be undone.
- A new machine can be qualified honestly. A named person saves the approved program for the next step only, a dry run with no stock or a test cut in soft material, with `lsh job qualification-export` or on the Mac app's Gate tab. The file and its setup sheet say what it is for, and it is not a release. A dry run or test cut can no longer be recorded when no program was saved for it. Before, the program came out only after all four steps were recorded, so somebody had to record steps that had not happened.
- The job editor's answer no longer slows down with every job version ever imported, and one damaged old job file no longer stops every draft: the answer names it. A machine setup imported for one machine is offered for a second machine that has the same one.
- The release gate and the setup sheet name a tool with less life left than the job plans to use. It does not stop the release.
- The setup sheet gives the floor a pocket or contour is cut to when stock is left on it, leaves out a drill's feed because only its plunge feed is used, and never prints -0.
- A job for a part revision that is no longer the latest is told so in the job editor, on import and on run, not first by the release gate after the run.
- When a tool does not pass the tool check, the release gate gives the reason, instead of saying that the Tools tab has it.
- The setup sheet lists each finding that was accepted, with its operation, who accepted it and the reason, so a reason such as "watch the load meter" reaches the operator.
- A tool measured again at the same length no longer makes a released setup sheet say to run the job again. The sheet also gives each tool's measured diameter.
- A mistyped field name in a job, setup or force data draft is a problem instead of being dropped, so a misspelt peck depth no longer drills a hole in one plunge. A value left from another kind of operation is noted as not used.
- A person can go back to an earlier version of a job: importing its job file again, or recording it unchanged from the job editor, makes it the latest version. Before, the import, the editor and the gate each refused and pointed at the others.
- A new version of a job says so when somebody has recorded another version since the one it was filled from, and who. Before, recording it undid their change without a word.
- A spindle speed, feed or floor height with more decimals than the program writes is refused with the rounded number to use, instead of failing the run later or being rounded in the program without a word. The setup sheet prints these with every decimal the program has.
- The release gate refuses a job whose finished part envelope is more than 0.1 mm larger than the inspected part on any size, because stock left inside it would pass as finished, and says that nothing compares the finished shape with the part's model.
- An approval counts only while what it rests on is unchanged (the part's requirements, answers, geometry inspection, requirements check and accepted findings) and while the person who gave it is still an approver. The gate says why one does not count, and the same person can approve again. Releases already made are not affected.
- The setup sheet says how the program takes tool length: `G43 H` for each tool, or, for a controller without it, that there is no compensation and the work offset Z is set with this tool's tip. It also gives the safe retract height, how rapids were taken to move and the home position.
- The setup sheet prints what the controller's G54 to G59 register must hold, and says what the figure assumes. Before, it printed the part origin's place in the machine's own frame as "machine coordinates", which differs from the register by the gauge line's position: 90 mm in Z on the sample machine.
- A program is not released for a part whose own requirements check failed, is missing or is out of date, or from stock of another material than the part's revision names. Requirements the hub cannot check, such as a thread or a finish, are named to the approver and on the setup sheet.
- The ISO post refuses a work offset that turns the part's axes, and a rotary axis away from zero; the independent reader refuses both too. Before, a turned offset was posted as a plain shift, so the program cut in the wrong place.
- More than one tool in a job needs tool length compensation, or the job is refused.
- Pocket stepover is capped at 0.85 of the smallest certain floor diameter, and so is that of a contour with more than one pass. A face's is capped at the flat of the cutter.
- Programs retract to a declared machine-coordinate safe height (`G53 G00 Z`) before a tool change, a spindle stop and the end, and the reader checks it.
- Rapid moves are checked over the whole box they may sweep, with the declared rapid motion of the controller.
- The independent reader keeps its own axis model and move timing.
- Pockets and contours cut with a library cutter, or any cutter with a diameter tolerance, a corner radius or a neck, are no longer refused at the end of each level: the cutter leads off the wall and lifts at feed before the rapid. Their programs have two more feed moves per level.
- A long straight cut no longer leaves uncertain material that only more verification subdivisions would settle.
- A rapid lift along a tilted tool is no longer refused because of rounding in the axis positions.
- A machine qualification counts only for the controller settings and spindle nose it was recorded with. Before, a job file could turn off tool length compensation, claim straight-line rapids or lower the retract height and still pass on steps recorded for other settings. Steps already recorded keep counting for jobs with the settings they were made with.
- Only an inspection of the part's own geometry file opens the release gate, and a cross-check that disagreed stands until one agrees. Before, the last inspection won, whatever file it was of.
- Quotes, order drafts, the geometry summary and the production gate use that same inspection. Before, they took the last one of any file, so a quote could be worked out from a fixture.
- The Mac app shows a part whose only open requirements are ones the hub cannot check as "not all checked", not "not met", says so in the hub's words when the check ends, does not count it as an alert, and no longer says that a part needs a requirement before it can be quoted.
- A recheck that does not reproduce a result closes the release gate for it, and an acceptance made on an earlier run no longer keeps a rerun from being released after an engine update.
- The tool length offset is cancelled on every machine-coordinate retract and turned on again, with its H number, on the next block that moves Z. Before, a control that cancels the offset at `G53` would have run every move after a tool change a whole tool length too deep. The reader refuses a program whose height depends on the control.
- The whole modal state is written again after every tool change.
- Programs are now post version 0.2.0. A machine setup declared for post 0.1.0 has to be declared again with a new profile version, and the machine qualified again, because the older programs are not the ones it would run now. The refusal says so.
- A job whose linear axes are not named X, Y and Z, or whose axis moves the tool another way than its word means, is refused with the axis named. Before, an imported job with X the wrong way round passed every check and would have cut a mirrored part.
- The reader refuses a position or feed written with no decimal point.
- A drill or plunge feed above the cutting feed no longer fails the job, and neither do two heights closer together than the program's last decimal.
- Power, torque and deflection are worked out from the metal each move meets, followed over the declared stock, and a finding names the move and the width and depth of its cut. Before, they used the step-over the job typed, so a full slot could pass as a light cut. Drilling and plunging are checked for power and torque too.
- A cutter that is not declared to cut at its centre is no longer sent straight down into metal. Say so on the cutter (`centre_cutting`), or in the job for a cutter whose record does not say; the job form asks, and shows what holds when nobody says. A tool's page shows what the cutter's record says. A cutter whose edges run to a point, such as a ball, may still be plunged unless somebody says that it does not cut at its centre. Before, a pocket plunged any end mill into solid stock without a word. The Mac app's cutter form has the field.
- A step-over typed far too small, such as 0.001 mm for 1 mm, is refused before the run with the advice to widen it, when finding the metal between the passes would take longer than the work cap allows.
- A cutter that is not declared to cut at its centre is no longer sent straight down into metal. Say so on the cutter (`centre_cutting`), or in the job for a cutter whose record does not say; the job form asks. Before, a pocket plunged any end mill into solid stock without a word. The Mac app's cutter form has the field.
- A tool's structural sections are listed one way everywhere: from the tip up to the holder face, and their lengths must add up to the stick-out. Before, the job form asked for them from the gauge line down while the check read them from the tip, so a tool could pass its deflection limit at less than half its true bending. A job file says so with `"structural_sections_from": "tip"`; an older job that does not say is checked in the worse of the two orders.
- Spindle power and torque include the edge force a material declares, in drilling and plunging too. Before, only the peak force did, so a cut could be over the spindle's limit and pass.
- A cutter with a corner radius or a taper is priced for the thinner chip and longer edge it has there, in force, deflection, power and torque. Before, a shallow finishing cut could read 28% less force than the material's own data gives, or 42% less with its edge force, and pass its deflection limit.
- The peak cutting force prices every tooth in the cut at its own chip thickness and adds the teeth as vectors, so the deflection of a slotting cutter is no longer overstated.
- A tool positioned by a point above its tip is refused: every height in a job is the tip's, so it would have cut deeper than the job says.

### Storage and speed

- Event logs roll over into segments of 16 MiB; the hash chain links segments.
- Nothing is ever cut from a log. What a stopped writer left is moved to a file beside it, and an old `events.head` (a restored backup, a sync tool) is refused instead of hiding the entries after it; `lsh verify --restore-head` brings them back.
- `lsh verify` works out each R&D conclusion again from its trials.
- Digests are taken over the stored JSON, with a format version, so a log written by a newer `lsh` is refused rather than misread.
- Size and text limits are checked when a command arrives, not when an old log is replayed.
- The shop queue keeps a cache of each customer's orders, so a shop read does not replay every customer.
- Commands are planned on a copy of the state and committed under the lock only if nothing changed meanwhile; a plan that ran an outside worker is made again only under the lock.

### Server security

- A request whose body length is ambiguous is refused, and a body left unread closes the connection.
- One client address may hold at most 8 connections, and must send its headers within 5 seconds.
- Trial sign-ups are limited per client address, and each trial token's calls and storage are limited.
- On Linux, workers can run in a sandbox (`"sandbox": "linux"`); `lsh serve-http` refuses a worker with no sandbox unless given `--allow-unsandboxed-workers`. In it a worker has no socket of any kind, and cannot slow, pin or limit another process.
- A trial tenant's writes take turns, so uploads sent together no longer pass its storage limit many times over.

### Design

- A FieldCraft deflection is that of the loaded face that moved most. Before, it was averaged over all loaded faces along the net force, so adding a clamp could make a wall that moves too far pass its `deflection_at_most` requirement. Run the worker again for any part with more than one load.
- A SolidCraft edit no longer puts the old drawing or mesh on the new revision. The reply names the files it left out.
- A part whose name holds a comma no longer gets a broken STEP header from the build123d worker, and an overlap the CAD kernel cannot measure stops the assembly check instead of reading as no overlap.
- Customer agents can read a design's context, dry-run an edit and propose it, through the gateway. A source rebuild there needs a sandboxed worker, and only a named person on the hub adopts a proposal.
- An edit keeps its base's parameters, material and quantity unless it says otherwise, and the reply names what it kept. Before, an agent's small edit of a design saved with a parameter set the parameter back and dropped the material and quantity.
- `design propose` takes `--parameters`, and a proposal records the parameters it was built with.
- Saving a design with nothing changed is answered with the submission already recorded, not refused.
- Declining one of several proposals for a request leaves the request open while another waits for a decision.
- The Mac app's Design tab can hand a goal to an agent of your choice over MCP, scoped to one part, revision and request.

### Products

- Evidence counts only while nothing it rests on has changed, failed or been answered against it since, by one rule for every gate, matrix, study and hint. A level that would not pass now says so in `lsh gate show` and stops the next gate; before, a product could reach `production` after its assembly check had failed. A pass already on record still reads. Prices take no level back, and an assembly check run again that says the same changes nothing; `production` names a limit on cost or lead time that no longer holds.
- An open or rejected assumption on a sub-assembly stops the gates of every product that holds it. So does an open assumption that a result names.
- `production` no longer counts a part requirements check made before the part's requirements or questions last changed.
- `pilot` reports a substituted part in any unit that was measured, and a unit that failed what another passed. A measurement stops counting once its unit is changed.
- Withdrawing a requirement a revision failed no longer lets it pass `pilot` in silence: a named person accepts going on without it. A withdrawn requirement can be added again, and its results still count.
- A study with more than about 1,950 candidates can be concluded. Before, it took up to 10,000 and could then never be closed.
- A study says how to judge a candidate again that was added before its prices were known.
- A product revision too large for the log is refused with its size and advice to split it, not with a storage message, and a build of a product with thousands of lines can be started.
- `design rebuild` takes a design proposal or a part revision too, and `concept` judges a part that came from an adopted proposal by its latest rebuild. Before, such a part was reported as "imported, not rebuilt" and could not be rebuilt.
- `lsh verify` judges assembly checks and structural records again from their stored files, and refuses one that says something else.
- A screwed joint is judged from the real stack along its axis: where the head sits, any gap, which way the hole opens and whether the hole suits the thread. Before, an M5 screw passed into a 1 mm hole, into a 4.95 mm hole and across a gap. What the hub cannot tell is uncertain, not a pass. Assembly checks with a fastener need running again.
- A screw's head is read from its standard, its name or a `head` attribute, so an ISO 14581 or DIN 965 screw is known to be countersunk. One that states no head, such as "M5 x 16 screw", leaves the joint uncertain instead of being taken for a cap screw; the finding says what to add. `M8x1,25` is read as a pitch of 1.25 mm, not 1.
- Screws and dowels between the same two parts, and counterbored holes, are told apart. Before, such a joint could only fail.
- A design proposal that was declined, or that nobody has adopted, can no longer be put in a product, priced or bought. Lines already recorded still read, and the `concept` gate names them.
- `product revise` refuses a revision based on one that is no longer the latest, and names what changed since. Before, the second of two agents working at once undid the first one's change without a word. After a study's variant is chosen, the product goes on from that one, whatever variants came after it, and `study choose` says so.
- Every revision past a baseline is a change with a reason until one is recorded, also when the revision that holds the level is not the latest or the parent.
- A lot recorded on the wrong unit, a delivery counted wrong or a replaced part can be put right with `build correct-install` and `build correct-delivery`, also after the build is finished. The first record is kept with the reason, and `build where-lot` names units that no longer hold a lot. A finished build left short by a correction is listed as open by `build as-built` and does not count at `pilot` until the rest is recorded. Before, a recall found the wrong units and nothing could change that.
- Finishing a build names the units that no lot is traced to.

### Signed acts

- An approver can register a signing key (`lsh person new-key`, then `lsh person register-key`). From then on nothing is written in an approver's name without their signature over exactly what is written: sign with `lsh --sign-key`, or `--sign-with-caller` for a program that holds the key. The log stores each signature, and reading the log checks it again.
- Later keys are admitted by someone who already signs. A person who holds a key adds their own further keys; nobody else can. A first key comes with a recovery key, or an explicit `--no-recovery`.
- Agents may go on writing while a person signs, and a job run is not done again.
- An approval is for the shop machine its job names. Before, the same job for another machine could be exported on it.
- An approval says in the log what it rested on, and a delivery which item arrived. If an agent changes that while a person signs, the person is asked again. Once approvers sign, an approval recorded before the first key no longer counts.
- A disk error while signing is told at once. Before, the act could be written up to four times and the person told that nothing was written.
- An `events.head` put back by one act no longer drops an act that a person signed, such as the revocation of a stolen key.
- The Mac app can make a signing key in the Secure Enclave (Settings, General), save a recovery key, add and revoke keys, and signs with Touch ID. Activity shows which key signed an entry.

### Mac app

- The Touch ID prompt names what you are signing for, such as the result or the file.
- Clearing the approvers field while changing the sourcing policy is refused. Before, it made you the only approver.
- A job check's answer is shown only for the machine and tools it was asked about, and an import refuses a quantity the hub cannot hold before it creates the part.
- A refusal shows everything the hub said, in every sheet and page: each finding, and what to do next. Before, most of them cut "what to do next" to one line of capitals, about 37 letters on the quote panel.
- Quote statuses are read by one `lsh` process for all quotes, and only when the workspace or shop has changed or a quote has run out. Before, bringing the app forward started one process for every quote.
- A quote says which service it is for, standard or expedite, and how many working days from confirmation it promises: on its card, in the lists and in Copy summary. Beside that is the date it would ship if it were confirmed today, as the hub answers now. Before, an expedite quote looked like a dearer copy of the standard one.
- A valid quote that the hub would not let you order, because the backlog has grown past the days it promised, says "Quote again" and why. Before, it read as valid.
- The Measured column says mm, and gives the figure in the requirement's own unit too, such as inches. It has enough decimals to show why a dimension is not met: 20.0214 against a limit of 20.021 no longer reads as 20.021.
- A cross-check whose two methods disagree says so in its message, with the difference. Before, it closed on a green "cross-checked it". Inspecting and making a new revision say it too when the inspection does not pass.
- A requirements or manufacturability check says "check again" once a requirement, a question, the inspection or the shop's machines and prices have changed after it. Before, a requirement confirmed after the check showed as met.
- The app asks before you lose work, and lists what would go: designs not saved to the harness, an open form, a running command or design agent. It asks when you quit, close the window, install an update, change workspace, or change page or theme from the menu.
- A machine, price book or sourcing policy that somebody else declared while your form was open is not overwritten: nothing is sent, and what you typed stays. A new machine under a name already declared is refused too.
- Print and Save as PDF read the setup sheet from the hub again first, and every page says when it was read. Before, a sheet could go to the machine from an answer read before a tool was measured again.
- A product's page shows the gate level that still stands, and why a level it passed no longer does. Before, a level stayed on the page after what it rested on was withdrawn.
- A released setup sheet no longer passes its measurements off as today's. The hub names each library tool that was measured again, changed status or can no longer be used since the release; the app shows that, asks before it prints or saves, and prints it under the release. The column that said "Measured now" says "Measured at the release".
- The setup sheet names the frame a fixture's converted corners are in, such as machine coordinates. Before, their column was headed as the work offset's frame, which they are not.
- The app shows what others write to the workspace or the shop within a second or so, on every page. Before, it followed only design changes, so an inspection, a job run or a new price made elsewhere stayed hidden until you ran a command.
- Revising a machine or the price book keeps every declared field the form does not show, such as wall limits, lead times and physics pricing, and lists them. Before, a revision deleted them.
- Every signature has its own Touch ID prompt, which names the act: recording a qualification step says which step, not which file was stored for it. If something the act rests on changes while you sign, you are asked again and told so. Drawing a part, storing a file you chose and measuring a new revision never ask: the app records them in its own name.
- The unit picker for an STL file names each unit in words. Before, micrometres showed as "MM" beside "MM".
- The activity feed and Design tab read every segment of a tenant's log, so they keep seeing new events after the log passes 16 MiB.
- The Design tab says plainly that it needs Apple's Command Line Tools for Python, and how to install them, instead of failing behind a system dialog.

### Agents and contributors

- `lsh research show <experiment>` prints one experiment. The experiment runner uses it instead of reading the whole tenant at every trial.
- The agent conversion suite compares what was really ordered with the brief: size, holes, material, quantity, tier and evidence, as the hub measures and holds them. Before, an agent that ordered the same cube for every brief scored 100%, reported under a model that had not run.
- A live conversion run survives a bad reply from the model, keeps each result as it comes, and does not score a fault of the server or the provider, also when the agent is an outside program that only saw its calls fail. The fast and trial paths really test that a repeated call is recognised.
- The product task suite checks that what was handed in is what the brief asks for and nothing besides, each part's size and holes against the brief and each recorded price against the listing, and takes only an assumption about the gap itself. Before, an agent that invented a price qualified for a higher design level than the honest one.
- A fault in `lsh` or a worker during the product task suite is not scored and nothing is recorded. Before, it counted as the agent's failure and could lower a class's level. The suite also checks the policy and class before the first model call, and always prints its report.
- One result counts as one trial. The hub refuses a measured trial that rests on a file another trial of the experiment used, and a simulated one that brings no new file. Before, one report given three times could be promoted as a measured practice.
- `fieldcraft simulate` checks the block against its arm, refuses a block already solved there, and compares arms on the same loads, supports and material. An experiment now needs a different case for each trial.
- An experiment runner that is cancelled (SIGTERM) closes its run as Ctrl-C does, and a run left open by a killed runner is refused with the commands that close it.
- A trial command that crashes or runs past its time is recorded as a failed trial. Before, nothing was, so a plan run again until it finished could promote an arm that broke every other time.
- Keys and tokens are taken out of trial errors, reasons and notes before they reach the log, also from JSON quoted inside other text and from a quoted value with spaces, and the hub refuses text shaped like one in a reason, a trial's failure or its note. Before, a trial command's whole command line could be written there. A plan can name the variables its trial command needs (`trial_env`).
- A trial or model command that runs past its time, or is interrupted, is stopped with everything it started. Before, only the first program was, so a script's solver or machine program carried on.
- `ledger_value measure` gives Silver only from a 20% gain in measured reconstruction times. Before, any supported result counted, such as 5% in simulated trials.
- The STEP generator refuses a hole depth given without `through=False`, and any size that is not a finite number. Before, `HoleSpec(x, y, d, depth_mm=5)` drilled right through the part and said nothing.
- The Python environment the README sets up in the repository no longer fails `check.sh`, and Git ignores it.
- `scripts/check_clients.py` reads every way the Python side calls `lsh`, and says how many calls it could not read. Before, it passed over 17 of them.
- No Python command guesses at a shortened or misspelt option any more; it stops and says so. Before, the documented `agent_conversion --mode openai` ran the scripted stand-in and printed a perfect score. The flag is `--provider`.
- `AGENTS.md` is a map; build status lives in `docs/status.toml`.
- `bash scripts/check_swift.sh` compiles the Mac app's screens and its test on Linux against stand-ins for Apple's modules, and runs its client's smoke test against `lsh`, with no Mac.
- `bash scripts/check.sh` runs what CI runs, also on the Python 3.9 of Apple's Command Line Tools.
- `lsh commands` lists every command, flag, hub command and gateway tool; `schema/commands.json` is its checked-in copy.
- Recipes, a glossary and decision records are in `docs/`.

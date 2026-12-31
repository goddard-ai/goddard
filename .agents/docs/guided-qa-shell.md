# Guided QA desktop and daemon

The QA window keeps presentation state local. `src/app/qa/controller.rs` maps
daemon snapshots onto the desktop shell and runs requests off the window thread.
The window starts without selecting or launching a check. When the daemon
finalizes Done or records a report link, the shell starts the next runnable
check only while visible and active. Later and ordinary restore do not start one.

`Command::GuidedQa` uses the daemon owner credential. Agent and paired
credentials cannot dispatch it. The daemon manages the mutable review store,
target process lifetime, verified readiness, review proof and ref operations.
A Start reserves a versioned attempt; a ready receipt must match the attempt,
target, check, fixture and exact revision. The browser URL alone grants no
verdict authority. Both Done and Undo recheck the live target.

Reports use the Boss report journal and message acceptance receipt. Reopening
reconciles pending delivery by report ID before offering verdicts. The report's
original attempt and observed build survive refresh. A verified repair note
adds linkage to the report. The reviewer must still run the updated check.

The results proof binds the review generation, candidate, current check outcomes
and verified Git delivery inputs. The daemon claims it on a single Promote,
then journals the exact candidate before any ref write. It reconciles the same
operation after interruption. It can supersede an operation only when the Git
journal proves no ref write was attempted. Verified delivery has its own receipt
and checkout cleanup can be retried independently.

For the author-facing target contract, see [Guided QA target adapter](guided-qa-target.md).

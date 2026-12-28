# Employee worktree submission

Employees assigned to daemon-managed Git worktrees land their own completed
unit with:

```sh
goddard-agent merge submit
```

Submission is opt-in per project — the flag lives on the registered project
and survives daemon restarts. Until the boss enables it with
`goddard-agent boss script --text 'op(#{type: "setProjectSubmissions", project: "<name>", enabled: true})'`,
`merge submit` fails with "submissions not enabled for this project".

These settings are scripting-only operations invoked through the Rhai `op`
binding; substitute the project and branch placeholders before running them.
Use `goddard-agent boss --help` to discover capabilities or correct usage, and
`--schema` only for precise machine contracts. Help does not override
authorization or workflow limits.

The QA branch defaults to the daemon-global setting (normally `dev`), and the
boss can retarget a single project with
`goddard-agent boss script --text 'op(#{type: "setProjectQaBranch", project: "<name>", branch: "<branch>"})'`
— the override covers both `merge submit` landings and the review train; omit
`branch` or set it to `()` to clear it. An explicit project override or a
global target other than `dev` must already exist locally.

With the default `dev` target and no project override, the first submission
creates a missing local `dev`. If `origin` has a `dev` branch, Goddard fetches
and tracks it. For a single-branch clone, this adds `dev` to the branches
fetched from `origin`. If `origin` is absent or has no `dev`, Goddard starts from
local `main` without setting an upstream. Submission stops if Goddard cannot
check a configured `origin` or neither base exists. Branch creation is local
and happens after verification or when the work is already integrated.

If the QA branch has no checkout, Goddard creates a temporary managed worktree after source
verification passes. Goddard removes it when safe. If the landing succeeds
but cleanup cannot finish, the CLI returns the landed SHA and a
`cleanupWarning` with the checkout path and reason. A checkout left after a
daemon crash remains available for inspection.

The daemon queues submissions in arrival order per repository, sharing the
queue with `/land` from every client and worktree. Separate repositories can
land independently. A conflict or failure releases the queue; resolve the
affected worktree before retrying. Desktop, web, and mobile show queue position
and allow canceling unstarted landings; a job that has begun cannot be canceled
through the queue. Status and cancellation stay responsive while Git workers
are busy. Duplicate `/land` requests for the same source and target attach to the
existing job. Source HEAD/branch changes while waiting cause a failure before
integration, so a queued request cannot silently include later commits.

Job state is in memory, with up to 128 terminal results retained for 30 minutes.
After a disconnect, clients reconcile status without resubmitting. A restart
or expired result reports that the prior outcome is unknown; inspect Git state
before retrying. The CLI still waits for its final submitted SHA.

When a submission reaches the front of the queue, the daemon checks the
employee and QA checkouts and fetches the QA branch's configured remote
upstream. A failed fetch stops submission. Branches without a remote upstream
keep using the local QA tip. If QA is behind, the fetched tip becomes the
base. If QA is ahead, the local tip remains the base. If they diverge, the
daemon merges the fetched tip into the local history in an isolated detached
checkout. This preserves both histories, including commits with QA approvals.

If the integration merge conflicts, resolve it in the sync checkout named in
the error. Stage only the resolved files there, run `git commit --no-edit`,
verify the result, then retry `goddard-agent merge submit` from the employee
worktree. The daemon accepts the resolution only for the same two parent
commits. Leave the shared QA checkout alone. Escalate decisions that need
human input.

The daemon rebases the employee's work onto that base, skips patch-equivalent
commits, and squashes the employee changes into one reviewable commit. It
runs `git diff --check` and any repository-local `agent-merge.verify` commands
before fast-forwarding the QA checkout to the combined result. The unit
commit carries the original messages and every `Test-Plan:` trailer. A
successful command prints the landed SHA. The upstream may advance again
before a push. Submission does not push to the upstream.

Do not edit the worktree while submission is running. If the rebase conflicts,
the command leaves the rebase in progress and leaves the QA branch unchanged;
resolve the conflict in the employee worktree, continue the rebase, rerun the
required verification, commit any repair, and submit again. Verification or
checkout failures also leave the QA branch unchanged. Report conflicts and
failures to the boss with `goddard-agent boss report-blocker --text 'BLOCKER'`, or include
the outcome in the task finish. Never claim a unit landed until the command
returns its SHA.

The desktop command **Configure Merge Submit Backup** lets the user confirm a
dedicated Git remote branch for a registered project. The daemon pushes the
landed SHA and its history to that one ref, including any earlier local
commits missing from the backup. Git creates the destination branch on the
first push if needed. A different QA branch or effective push URL requires
confirmation again.

When enabled, the CLI result includes a `backup` object with a `pushed` or
`failed` status alongside the local landing SHA. A failed push leaves the
landing and the submission record in place. Reopen **Configure Merge Submit
Backup** for the project to retry that commit after resolving the remote
problem. A subsequent successful backup includes earlier landings in its
history.

Bosses should include “agent-merge per rules” in assignments that use a
daemon-managed worktree. The assigned employee commits, submits, and reports
the SHA; a separate Worktree Integrator employee is not needed.

Employees must not prompt or steer the Boss or their supervisor during a turn.
Report submission results in the normal turn-end/final report. Use
`goddard-agent boss report-blocker --text 'what needs attention'` only when
supervisor or human action is genuinely required to proceed. Recoverable check
failures should be fixed within the assignment.

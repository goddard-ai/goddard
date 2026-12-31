# Review pending work with QA sessions

Enable QA Sessions in Settings → Experiments. Use a local repository with an
`origin` remote. Enable project submissions to submit work from agent
worktrees. With origin sync enabled, the remote must accept atomic pushes and
Git notes refs.

## Configure a project

1. Search the command palette for QA and edit the project's QA settings.
2. Choose a ready branch such as `next` and a pending branch such as
   `pending/alec`. Use a fresh pending branch if the existing one has commits
   without checklist notes. The ready branch must differ from the default branch.
3. Enter the install and foreground dev commands for the isolated checkout. For
   a browser target, have the dev command listen on `GODDARD_QA_PORT` and set
   the first Open target to something like
   `Open in browser=http://127.0.0.1:{port}/projects`. Keep `{port}` literal in
   the Open target. For a native target, use the first Open target to run a
   foreground command that starts the test app.
4. Save the settings. Goddard gives the launched processes a separate home,
   profile and temporary directory. Your test tooling must honor those paths.
   An external server URL needs an independently verifiable setup and is
   blocked by the current managed launcher.

Starting QA on a saved session that borrowed your regular checkout attempts to
restore it safely. Keep any local edits before retrying if Git refuses recovery.

## Submit checks

From the submitting worktree, stage check edits before submitting the commit.

```sh
goddard-agent qa list
goddard-agent qa add --group Uploads --title "Retry an upload" --text "Retry a failed upload and verify only one copy arrives." --scenario failed-upload
goddard-agent merge submit
```

Use `--requires ID[,ID...]` for prerequisite checks. Use `--scope PATH[,PATH...]`
only when the paths cover the entire verification, including the scenario and
fixture. With no scope, changes to the tested revision can require a retest.

Use `qa update ID --text "…"` to revise a check, `qa retest ID` to request
another pass, and `qa remove ID` to retire an obsolete check. To link a repair,
stage `goddard-agent qa retest ID --report REPORT_ID` before submitting. Copy
both IDs from the Boss Chat report. Use `qa discard` to abandon staged edits.

Each submission records a note under `refs/notes/goddard/checks/<pending-branch>`,
even when the checklist stays the same. Keep published history append-only and
sync the notes. A missing note prevents review of its snapshot.

## Review a snapshot

1. Start QA from the project's Completed event in Boss Chat or from the command
   palette. Select a check and choose **Start check**. Reopening a saved session
   restores progress without launching another check.
2. Follow the instruction in the test app or QA window and review the result.
   For a manual check, check the build revision and the required starting state,
   then confirm **Verify manual setup** in QA.
3. Use **Done**, **Report issue**, or **Later**. **Undo** is available for three
   seconds after Done. When the pass finalizes or a report is linked, QA prepares
   the next runnable check while the window is active. **Later** parks the check.
   Select a deferred check and choose **Make ready** when you can run it.
4. Use a text report to tell Boss what happened. QA saves drafts with their
   observed revision. A linked report blocks the failed check and its dependents. Unrelated checks
   can still run. After a repair lands, choose **Refresh** and run
   the retest. A pass transfers only when the declared scope and dependencies
   prove it still applies. Use **Retest** to invalidate an earlier pass.
5. In **QA results**, review the tested SHA and destination and choose
   **Promote** once. Goddard verifies local ready and, with origin sync enabled,
   origin ready. An empty checklist is eligible only after Git note replay
   verifies the snapshot. Newer pending commits stay queued for the next review.
6. If QA reports a cleanup problem after verified promotion, retry cleanup in
   the same session. Goddard preserves a checkout that contains local changes.

## Connect a scenario

A named check needs a ready receipt from the isolated test target.
`GODDARD_QA_FIXTURE` points to the private fixture input for the current attempt.
The browser adapter at `GODDARD_QA_GUIDE_ADAPTER` helps dev-only code seed the
starting state and signal when the target is visible. Use the actual running
build's revision in the adapter. Call `connectGuidedQa` with the fixture and
provide a `prepare` callback that seeds and opens the target state. Return
an `isReady` callback that verifies the state and visibility. A legacy socket
acknowledgement alone leaves the check blocked.

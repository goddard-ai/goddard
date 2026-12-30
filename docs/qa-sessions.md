# Review pending work with QA sessions

Enable QA Sessions in Settings → Experiments. Use a local repository with an
`origin` remote. To submit work from agent worktrees, enable project submissions.
For synchronized sessions the remote must accept atomic pushes and custom Git
notes refs.

## Configure a project

1. Search the command palette for QA and edit the project's QA settings.
2. Choose a ready branch such as `next` and a personal pending branch such as
   `dev/alec`. If `dev` already exists, use a different prefix such as
   `pending/alec`. Use a fresh pending branch when the existing branch has
   commits without checklist notes. Leave origin sync enabled to share changes.
3. Enter the install and dev commands that should run in the isolated checkout.
   For an externally managed server, enter its URL instead. You are responsible
   for making that server run the tested revision.
4. Enter Open targets in the order you want them offered. For example,
   `Open in browser=http://localhost:5173 | Open on iOS=pnpm dev ios`.
   The first target is the default. A configured external server takes priority.
5. Save the settings. Both branches are required. Every session tests an
   isolated worktree.

If you used single-commit QA, start QA to confirm the branches. Goddard suggests
`next` for the ready branch and keeps your saved commands. If an earlier session
is still open, starting QA first closes that session and restores any borrowed
checkout. Save any local changes before retrying if Git refuses cleanup.

## Submit checks

From the submitting worktree, review the outstanding checks and stage edits
before submitting the committed changes.

```sh
goddard-agent qa list
goddard-agent qa add --group Uploads --text "Retry a failed upload and verify only one copy arrives." --scenario failed-upload
goddard-agent merge submit
```

Use `qa update ID --text "…"` to revise a check, `qa retest ID` to request
another pass without changing the wording, and `qa remove ID` to retire an
obsolete requirement. To link a repair to a Guided QA report, stage
`goddard-agent qa retest ID --report REPORT_ID` before submitting. Copy both IDs
from the Boss Chat report. The repair gives the reviewer a retest to run. Use
`qa discard` to abandon the worktree's staged edits.

Each submission records its checklist changes in a note under
`refs/notes/goddard/checks/<pending-branch>`. A submission without edits records
an empty change list. Keep published history append-only. Direct commits without
notes block checklist reconstruction.

## Review a snapshot

1. Start QA from a project's Completed event in Boss Chat or the command palette.
   Open launches a target. The terminal button shows the dev server.
2. Check off each passing item. Use Reply to discuss an item in Boss Chat.
3. After a fix lands, Refresh includes all intervening submissions. Unchanged
   checks keep their results. Revised checks and retest requests need a new pass.
4. Promote the reviewed snapshot when all checks pass. Later pending submissions
   stay queued. The repository controls how ready reaches its default branch.

## Optional Run buttons

A scenario name adds Run to a check. Your app or dev server connects to
`GODDARD_QA_WS_URL`, supplied to the dev command and Open commands. For browser
clients, configure the page's origin as a URL target. Your dev tooling must make
the session URL available to the page.

Goddard broadcasts a request such as
`{"type":"run","id":"REQUEST_ID","scenario":"failed-upload"}`.
Ignore unknown scenarios. If your client accepts a request, send
`{"type":"ack","id":"REQUEST_ID"}` promptly, copying the actual ID.
Every connected client can respond. Avoid sharing scenario names that contain
sensitive data. The loopback listener has no client credentials.
Acknowledgement only means the request was accepted. Verify the behavior
yourself before checking the item.

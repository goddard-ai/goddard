# Boss product thesis

Boss Chat should be sufficient to manage work across projects. You can ask
questions, delegate work, make decisions, and receive results in one familiar
task conversation. The sidebar and right panel are there when you want to
inspect the work in more detail.

## Keep Boss ready for the user

One Boss is a promise about the experience. The app can use independent
coordinators for unrelated requests while preserving a shared conversation.
A request can outlive the coordinator that delegated it. Give each coordinator
enough shared context to understand active work and a way to look up more.
Use explicit replies to identify the work when possible. A related prompt can
use the same work context even when a different coordinator handles it.

Spend Boss turns on judgment, delegation, and coordination. Employees and the
app can publish answers, blockers, outcomes, and deliverables directly.
Independent work should proceed concurrently, and the user should be able to
send the next prompt while it runs. Keep request state and authority in the app
so concurrent coordinators can respect cancellations, decisions, and ownership.

## What the Boss owns

Use these responsibilities to guide future changes. The command names and
employee handles below describe the intended interface. Check CLI help for
what ships today.

1. Resolve context. Use replies, recent conversation and work records to
   identify the project, request, employee or outcome the user means. Clarify
   consequential ambiguity before directing work.
2. Delegate. Define the outcome and success criteria, assign employees and
   arrange dependent phases into chains.
3. Direct. Steer, stop, resume or reassign work when requirements change.
4. Report. Answer questions about system state and work across projects.
   Inspect the evidence needed to answer accurately.
5. Resolve exceptions. Handle blockers, unexpected failures and work that
   finished without meeting its objective. Ask the user when a decision
   requires their authority or preference.

Employees perform and verify the work and report results. Goddard tracks
state, schedules resources, advances chains when their conditions are met,
routes events and publishes routine results. A Boss turn should be able to end
as soon as delegation succeeds, even if the work will take hours.

## Change an employee's settings without replacing the assignment

The Boss can change the model, reasoning effort, access mode, worktree and
base branch while an employee is working. Validate the requested setting
before interrupting the turn. Keep the same employee and transcript, apply
the change, then resume automatically when capacity and provider checks
permit. If restart fails, make the failure visible and preserve the pending
work. The user should never need to restate the assignment.

Use `boss employee model` with `--effort`, `boss employee access` and
`boss employee workspace` with `baseBranch`. Verified employees require
Auto access. Assistants keep their read-only workspace. Switching the base
creates a new worktree and leaves existing edits in the old checkout.

## Give the Boss enough context to choose its next action

Include the current request, explicit reply target, attached project,
relevant conversation and applicable standing instructions. Give a compact
overview of active work with employee handles, assignments, linked outcomes,
status, blockers and pending decisions. Prioritize the current request and
make omissions visible so the Boss knows when to look up more.

Keep progress summaries, tool activity, health metrics, resource usage, file
changes and verification details available through `boss inspect` on demand.
For example, “Who is fixing notifications?” should usually be answerable from
the overview. “Which test is still failing?” warrants inspecting that work.

Keep `boss instructions` available for managing standing instructions. The Boss
can list, show, pin, edit and retire them. Include applicable instructions
automatically and leave the full catalog and supporting evidence available
for lookup.

## Identify employees and route decisions reliably

Names can repeat. Give each employee a stable, unique number within the
Boss workspace and retain its UUID internally. A handle such as `june#42`
combines a readable name with the number that identifies the employee.
Preserve the number across renames and never reuse it.

Goddard automatically routes employee notifications to the last Boss
coordinator that directed the employee. Spawning establishes control.
An accepted steering, reconfiguration, stop or resume command transfers it.
Reading state leaves it unchanged. If the controller is unavailable, route pending decisions
with their request context to a replacement. No explicit watch is required.

Recording a notification and starting a Boss turn are separate decisions.
Routine progress updates state. A successful phase can advance its chain
automatically. Wake the controller when judgment is needed, for example when
a phase fails and the chain has no defined recovery.

## Give every event a reason to be in chat

An answer resolves a question. A blocker asks for a decision. An outcome tells
the user what happened. A deliverable gives them something to inspect, use, or
give feedback on. Routine spawn notices and handoffs belong in work details.
Give each event enough project, task, or outcome context to make sense alongside
events from other work.

## Protect the user's reading position

Favor conversational context and forward reading over strict chronology.
Append user replies to the end of the conversation and retain the quoted
event as context. Keep an answer with its question while the user is still
there. After the user moves on, bring the answer and enough original context
into the path ahead. An urgent blocker can also appear
just below what's visible. Preserve the content and scroll position the user
is looking at while the conversation updates.

Seeing an event, replying to it, and resolving a blocker are separate actions.
A clear boundary helps the user resume reading, and a blocker still needs a
decision after the user reads it.

## Start with the familiar task UI

Reuse existing task controls and presentation wherever they serve this flow.
Add UI when it helps the user identify the work, reply in context, or resume
reading. Judge a change by whether users can catch up and act from Boss Chat
alone, whether important results reach them without a backward search, and
whether new prompts can proceed while earlier work runs.

## Conversation and execution

The Boss Chat catalog row supplies a stable navigation ID, workspace and
composer settings. It cannot launch a provider or issue scoped commands.
Submit user messages through SubmitChatPrompt. Each independent request
owns a coordinator task. Follow-ups reuse the request’s coordinator.
Approved Counsel instructions and background notifications also use request
tasks. Provider compaction keeps the same task and restores instructions
and work context on the next prompt.

Clear advances the conversation’s event stream generation in place. Keep
request ownership, accepted payloads, delivery receipts and employee tasks
intact. Do not restore cleared appearances from task transcripts.

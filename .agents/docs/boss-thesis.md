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

## Give every event a reason to be in chat

An answer resolves a question. A blocker asks for a decision. An outcome tells
the user what happened. A deliverable gives them something to inspect, use, or
give feedback on. Routine spawn notices and handoffs belong in work details.
Give each event enough project, task, or outcome context to make sense alongside
events from other work.

## Protect the user's reading position

Favor conversational context and forward reading over strict chronology.
Place a reply beside the event it addresses. Keep an answer with its question
while the user is still there. After the user moves on, bring the answer and
enough original context into the path ahead. An urgent blocker can also appear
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

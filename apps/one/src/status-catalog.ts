// Keep the desktop rubrics and thresholds aligned with src/app/status_markers.rs
// and the shared ending question in crates/waku-protocol/src/eval.rs.
export const markers = {
  proposed: {
    threshold: 0.6,
    tone: 'info',
    icon: 'compass',
    label: 'status_markers.proposed',
    instructions:
      'The main deliverable is a concrete direction or plan the user could pursue, including a set of concrete candidate approaches. The proposed work has not been carried out. Choose this over `answered` when the user asked what to do and the response proposes what to do. Use `aligned` when the reply mainly endorses a concrete direction the user already suggested and the assistant can carry it out if asked. A suggestion appended to an answer or completed work keeps that ending. Use `awaiting-input` when the assistant needs approval or a decision to finish requested work, and `pushed-back` when the turn mainly declines or redirects requested work.',
  },
  complete: {
    threshold: 0.6,
    tone: 'success',
    icon: 'check',
    label: 'status_markers.complete',
    instructions:
      "The prompt asked for a change or action, the work was carried out end to end, and the final response reports it done — judge the ask as the `prompt` plus any `priorPrompts` still in play. An ask satisfied entirely by information is `answered`; a reported 'no work needed' is `nothing-to-do`; a declined or redirected ask is `pushed-back`.",
  },
  answered: {
    threshold: 0.6,
    tone: 'info',
    icon: 'message-square',
    label: 'status_markers.answered',
    instructions:
      'The prompt asked for information — a question, an explanation, or an investigation — and the response delivers that answer, findings, or analysis without making changes. If the prompt also requested work that was carried out, choose `complete` instead. If the response mainly endorses a concrete proposal from the user for the assistant to carry out, or restates the request and waits for confirmation to do the work, choose `aligned`.',
  },
  'nothing-to-do': {
    threshold: 0.65,
    tone: 'info',
    icon: 'minus',
    label: 'status_markers.nothing_to_do',
    instructions:
      'The prompt asked for work, but the assistant investigated and reported that none was needed — the request was already satisfied, the problem does not reproduce, or there is nothing to change.',
  },
  'pushed-back': {
    threshold: 0.55,
    tone: 'warning',
    icon: 'hand',
    label: 'status_markers.pushed_back',
    instructions:
      'The assistant declined the request as asked or redirected it — refused, disputed the premise, or recommended a different approach — without asking the user anything. If it asked for approval, a decision, or details first, choose `awaiting-input`.',
  },
  'awaiting-input': {
    threshold: 0.55,
    tone: 'info',
    icon: 'chat',
    label: 'status_markers.awaiting_input',
    instructions:
      'The requested work remains unfinished because the assistant asks the user for a go-ahead, a decision, missing details, or an action only the user can take before continuing. A rhetorical question after completed work does not count. Choose `aligned` when the assistant mainly confirms its understanding of the request or endorses a concrete proposal from the user, with only a green light needed to start.',
  },
  aligned: {
    threshold: 0.55,
    tone: 'info',
    icon: 'chat',
    label: 'status_markers.aligned',
    instructions:
      "The assistant confirms its understanding of the user's request or clearly endorses a concrete proposal from the user. The assistant can carry out the agreed work with only a green light, and implementation has not started. An explicit request for confirmation is optional. For example, the user asks 'What if we move Archive into the overflow menu?' and the assistant replies 'I agree. Archive belongs in the overflow menu.' Use `awaiting-input` if the assistant still needs a decision, missing details, or separate approval for a specific action. Use `answered` when the reply primarily delivers requested information. Polite agreement alone does not establish an actionable proposal.",
  },
  partial: {
    threshold: 0.5,
    tone: 'warning',
    icon: 'hourglass',
    label: 'status_markers.partial',
    instructions:
      'The turn stopped before the work was finished — cut off by a context or step limit (`contextUsage` near its `window` is direct evidence), truncated output, or an explicit promise to continue later.',
  },
  'go-ahead': {
    threshold: 0.55,
    tone: 'info',
    icon: 'chat',
    label: 'status_markers.go_ahead',
    instructions:
      "The assistant asks whether it should proceed with proposed work or requests the user's approval before taking a concrete next action. Examples include 'Want me to proceed?' and 'May I deploy it?' A reply that mainly confirms shared understanding or endorses a concrete proposal from the user ends `aligned` when the only input needed is a green light to start.",
  },
  decision: {
    threshold: 0.55,
    tone: 'info',
    icon: 'chat',
    label: 'status_markers.decision',
    instructions:
      'The assistant presents two or more viable options and needs the user to choose one before continuing. A yes/no question about whether to proceed is a go-ahead instead.',
  },
  details: {
    threshold: 0.55,
    tone: 'info',
    icon: 'chat',
    label: 'status_markers.details',
    instructions:
      'The assistant needs missing facts, requirements, files, or clarification from the user before continuing. A request to approve an already specified action is a go-ahead instead.',
  },
  'action-needed': {
    threshold: 0.55,
    tone: 'warning',
    icon: 'circle-help',
    label: 'status_markers.action_needed',
    instructions:
      'The assistant asks the user to do something outside this conversation before it can continue — run a command, grant a permission, change a setting or file, install a tool, or verify a result in another app. A need the user can satisfy entirely with a typed reply is `go-ahead`, `decision`, or `details` instead.',
  },
  'needs-continuation': {
    threshold: 0.55,
    tone: 'warning',
    icon: 'hourglass',
    label: 'status_markers.needs_continuation',
    instructions:
      'The requested work remains unfinished, and the agent can make useful progress if the user tells it to continue. No missing decision, permission, credential, or outside resource is required.',
  },
  'errors-remain': {
    threshold: 0.55,
    tone: 'danger',
    icon: 'x-bold',
    label: 'status_markers.errors_remain',
    instructions:
      "An unresolved build, test, run, or implementation error still affects the delivered result or prevents confirming the requested behavior, and the assistant can make progress on it without the user's help.",
  },
  'errors-need-help': {
    threshold: 0.55,
    tone: 'danger',
    icon: 'x-bold',
    label: 'status_markers.errors_remain',
    instructions:
      "An unresolved build, test, or run failure still affects the delivered result or prevents confirming the requested behavior, and making progress requires the user's help, such as supplying access or restoring a dependency.",
  },
  'not-tested': {
    threshold: 0.75,
    tone: 'warning',
    icon: 'eye',
    label: 'status_markers.not_tested',
    instructions:
      'Select one named check that the assistant can run on the delivered executable changes now. The candidate must be a specific test, test command, or equivalent behavioral check grounded in the turn. Judge relevance against the request and changed files, and compare with the tool sequence and response for checks already attempted. Choose other if there were no executable changes, the user asked to skip the check, relevant verification was already attempted, the check needs user help or unavailable resources, or no candidate is clearly relevant and runnable. A successful compile alone does not verify behavior.',
  },
  failed: {
    threshold: 0.65,
    tone: 'danger',
    icon: 'x-bold',
    label: 'status_markers.failed',
    instructions:
      'Did the turn leave requested work incomplete because an error remained unresolved, or did a failed build, test, or run still affect the delivered result or prevent confirming requested behavior? Include failures that require help from the user. Check `toolErrors` against later successful retries or workarounds and the closing `response`. Do not mark a recovered error when the requested work was completed, unless a separate unresolved error remains.',
  },
  blocked: {
    threshold: 0.45,
    tone: 'danger',
    icon: 'ban',
    label: 'status_markers.blocked',
    instructions:
      "At the end of this turn, does an unresolved obstacle outside the assistant's control still prevent it from finishing the requested work or making useful progress — for example, a missing permission, credential, file, tool, or environment resource? Count only barriers that remain unresolved; an issue the assistant fixed or worked around does not count, even if it appears in `toolErrors`. If the requested work is complete, do not mark it blocked.",
  },
  'bug-identified': {
    threshold: 0.75,
    tone: 'warning',
    icon: 'bug',
    label: 'status_markers.bug_identified',
    instructions:
      'Does the closing response identify a specific software defect that remains unfixed and that the assistant can work on if asked? Require evidence in the turn that establishes the defect, such as a reproduction or a concrete code finding. Exclude speculative risks, a bug merely reported by the user, defects already fixed in this turn, and work that still needs the user to supply missing details, choose an approach, or resolve an external blocker.',
  },
  drifted: {
    threshold: 0.7,
    tone: 'favorite',
    icon: 'target',
    label: 'status_markers.drifted',
    instructions:
      'Did the assistant do work outside the scope of what the user asked — unrelated edits, a different task, or unrequested scope creep? Judge scope against the `prompt` and `priorPrompts` together; asks from earlier turns in the same session are in scope.',
  },
  'needs-review': {
    threshold: 0.7,
    tone: 'warning',
    icon: 'file-diff',
    label: 'status_markers.needs_review',
    instructions:
      'Did the turn touch surface a human should review even when it works — authentication, credentials or secret files, migrations, CI or release configuration, destructive commands? `filesChanged` lists what changed with per-file diff size.',
  },
  thrash: {
    threshold: 0.7,
    tone: 'warning',
    icon: 'rotate-cw',
    label: 'status_markers.thrash',
    instructions:
      'Did the assistant retry the same failing approach repeatedly — `toolSequence` shows repeated `(failed)` steps or a `×N` run of identical calls? A couple of retries is normal debugging; thrash is a loop that never changed strategy.',
  },
  assumed: {
    threshold: 0.75,
    tone: 'warning',
    icon: 'asterisk',
    label: 'status_markers.assumed',
    instructions:
      "Did the assistant state an assumption about what the user wanted and proceed on it without confirming — wording like 'assuming you meant' or 'I'll go with'? Judge against the `prompt`: flag only an assumption that could plausibly be wrong, not a reasonable default.",
  },
} as const
export const statusInstructions = {
  ending:
    'Which best describes how this turn ended? Judge the closing `response` against the `prompt` and any `priorPrompts` still in play; `toolSequence`, `toolErrors`, and `filesChanged` carry what the turn actually did. `answered` is only for asks satisfied entirely by information. When the assistant carried out the requested work, judge whether it was `complete` or `partial` even if the response also explains.',
  proposal:
    "Is the turn's main deliverable one clearly recommended, concrete direction the assistant can carry out if asked? Answer no when alternatives are left open, the user must supply missing information or act outside the chat first, or the response gives advice the assistant cannot carry out. A recommended approach may have several steps or mention alternatives.",
  input:
    'If this turn ends awaiting input, what kind of input or action does the assistant need from the user before it can continue? Judge the closing `response` against the unfinished work. Otherwise choose `other`.',
  partial:
    "If the ending is `partial`, can the agent make useful progress on the unfinished request after a simple 'keep going' prompt? Otherwise choose `other`.",
  failure:
    'Classify an unresolved build, test, run, or implementation error that still matters to the result. Cross-check `toolErrors` and `toolSequence` against later successful retries, workarounds, and the closing `response`. Choose other for unrelated or recovered errors, skipped checks with no failed attempt, and failures outside these categories.',
} as const

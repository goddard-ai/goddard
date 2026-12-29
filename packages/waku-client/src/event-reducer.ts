import { isContextCompaction } from './transcript-presentation'
import type {
  ActivityItem,
  ActivityKind,
  AgentSession,
  ProviderResumeCursor,
  QueuedMessage,
  ReportedCommand,
  ReportTrigger,
  SequencedEvent,
  ThreadGoal,
  TranscriptBlock,
  TurnStatus,
  WireTranslation,
} from './generated'

/** A queued follow-up the daemon parked from an agent prompt or automation
 * run. The daemon owns its delivery and removal — clients must not submit,
 * edit, or locally delete it. Older documents have no `source`; those are
 * all composer-owned. */
export function isAgentQueuedMessage(message: QueuedMessage): boolean {
  return typeof message.source === 'object' && message.source !== null && 'agent' in message.source
}

/** Replace the daemon-owned slice of the follow-up queue with the daemon's
 * latest snapshot, keeping composer-queued entries; combined order follows
 * `created_at`. Mirrors `AgentSession::merge_agent_queued`. */
export function mergeAgentQueuedMessages(
  queuedMessages: QueuedMessage[] | undefined,
  agentMessages: QueuedMessage[],
): QueuedMessage[] {
  const combined = [
    ...(queuedMessages ?? []).filter((message) => !isAgentQueuedMessage(message)),
    ...agentMessages,
  ]
  combined.sort((a, b) => a.created_at - b.created_at)
  return combined
}

export interface PendingPermission {
  requestId: string
  title: string
  detail: string
  /** The i18n semantics behind daemon-composed title/detail; render through
   * the client's translator when present, else the fallback strings. */
  titleI18n?: WireTranslation
  detailI18n?: WireTranslation
  options: Array<{ id: string; label: string; labelI18n?: WireTranslation; allow: boolean }>
}

export interface PendingUserInput {
  requestId: string
  questions: Array<{
    id: string
    header: string
    question: string
    options: Array<{ label: string; description?: string }>
    multiSelect: boolean
  }>
}

/** The request-id prefix the daemon mints for `agentRenameSelf` permission
 * requests. The daemon owns these: they outlive the turn that raised them,
 * so clients keep them in a dedicated slot rather than the turn-scoped
 * `permission`. */
export const AGENT_RENAME_REQUEST_PREFIX = 'agent-rename-'

/** The request-id prefix the daemon mints for `agentProposeArchive`
 * permission requests — same daemon-owned, session-parked contract as
 * `agent-rename-`. */
export const AGENT_ARCHIVE_REQUEST_PREFIX = 'agent-archive-'
export const PLAN_FINALIZE_REQUEST_PREFIX = 'plan-finalize-'

export interface RuntimeEventResult {
  session: AgentSession
  permission?: PendingPermission | null
  /** Daemon-owned request — a rename or an archive proposal: set on
   * `permission` events carrying the `agent-rename-`/`agent-archive-`
   * prefix, cleared on `processExited` — deliberately not on `turnFinished`,
   * since the request outlives the turn that raised it. */
  daemonRequest?: PendingPermission | null
  userInput?: PendingUserInput | null
  /** A daemon-owned request (`agent-ask-`/`agent-rename-`/`agent-archive-`
   * id) resolved — answered on any client or drained with its runtime.
   * Callers drop the matching pending card whichever map holds it. */
  settledRequestId?: string
  settled: boolean
  removeRuntime: boolean
  error?: string
  /** The i18n semantic behind `error`, when the daemon composed it from a
   * known key rather than relaying provider text. */
  errorI18n?: WireTranslation
}

export interface ReducerClock {
  nowSeconds: () => number
  nowMillis: () => number
  randomUUID: () => string
}

const defaultClock: ReducerClock = {
  nowSeconds: () => Math.floor(Date.now() / 1_000),
  nowMillis: () => Date.now(),
  randomUUID: () => crypto.randomUUID(),
}

/** What an `error`/`localizedError` does to the open turn: unwinds an
 * optimistic pursuit with no submission, else fails the active turn and
 * stores the message as its assistant-visible reason. */
function failTurn(session: AgentSession, message: string, clock: ReducerClock) {
  // An optimistic pursuit turn has no submission to fail with. Unwind it
  // so the error cannot strand a spinner; if the pursuit does start
  // later, its own start report recreates the turn.
  const pursuit = session.turns.at(-1)
  if (
    pursuit && pursuit.status === 'running'
    && !pursuit.provider_turn_started
    && !session.messages.some((message) => message.turn_id === pursuit.id)
  ) {
    session.turns.pop()
    if (['connecting', 'working', 'waiting', 'background'].includes(session.status)) {
      session.status = 'idle'
    }
    return
  }
  const turn = activeTurn(session)
  if (!turn || session.status === 'working') return
  const hasAssistant = session.messages.some(
    (message) => message.turn_id === turn.id && message.role === 'assistant',
  )
  session.status = 'failed'
  if (!hasAssistant) {
    session.messages.push({
      id: clock.randomUUID(),
      turn_id: turn.id,
      role: 'assistant',
      content: message,
      created_at: clock.nowSeconds(),
      streaming: false,
    })
  }
}

function asWireTranslation(value: unknown): WireTranslation | undefined {
  const record = asRecord(value)
  if (!record || typeof record.key !== 'string') return undefined
  const args = asRecord(record.args)
  return {
    key: record.key,
    args: args
      ? Object.fromEntries(
          Object.entries(args).filter((entry): entry is [string, string] => typeof entry[1] === 'string'),
        )
      : undefined,
  }
}

export function reduceRuntimeEvent(
  current: AgentSession,
  wire: SequencedEvent,
  clock: ReducerClock = defaultClock,
  processExitError: string | null = null,
): RuntimeEventResult {
  const session = clone(current)
  const { kind, payload } = wire.event
  const result: RuntimeEventResult = {
    session,
    settled: false,
    removeRuntime: false,
  }

  session.runtime_event_cursor = {
    runtime_id: wire.runtimeId,
    epoch: wire.epoch,
    sequence: wire.sequence,
  }

  switch (kind) {
    case 'connected':
      session.provider_cursor = (payload as ProviderResumeCursor | null) ?? null
      if (
        session.provider_cursor?.provider === 'claude'
          && session.provider_cursor.resumeAt
      ) {
        const turn = activeTurn(session)
        if (turn) turn.provider_resume_at = session.provider_cursor.resumeAt
      }
      if (session.status === 'connecting') session.status = 'working'
      break
    case 'agentPresetSelected':
      session.agent_preset = typeof payload === 'string' ? payload : null
      break
    case 'autoTitleUpdated': {
      // Match AgentSession::set_provider_title: only the initial prompt
      // placeholder may be replaced; generated and explicit names are final.
      if (session.title.trim() && session.title !== 'New task') break
      if (session.auto_title?.trim() && session.auto_title !== 'New task' && !session.auto_title_is_prompt) break
      const title = typeof payload === 'string' ? stripInjectedPromptBlocks(payload) : ''
      if (!title || title === 'New task') break
      session.auto_title = title
      session.auto_title_is_prompt = false
      break
    }
    case 'availableCommands':
      if (Array.isArray(payload)) session.available_commands = payload as ReportedCommand[]
      break
    case 'promptSubmitted': {
      // A prompt reached this runtime — from another client, or the echo of
      // this one. Mirror the desktop's `adopt_submitted_prompt`, reusing the
      // submitter's ids so every client's projection names the same rows.
      const value = asRecord(payload)
      if (!value || typeof value.message !== 'string') break
      adoptSubmittedPrompt(
        session,
        value.message,
        typeof value.turnId === 'string' ? value.turnId : clock.randomUUID(),
        typeof value.messageId === 'string' ? value.messageId : clock.randomUUID(),
        typeof value.sentByTask === 'string' ? value.sentByTask : null,
        value.hidden === true,
        clock,
      )
      const prompt = session.messages.find((message) => message.id === value.messageId)
      if (prompt && asRecord(value.reportTrigger)) {
        prompt.report_trigger = value.reportTrigger as ReportTrigger
      }
      const origin = asRecord(value.referenceContext)
      if (prompt && origin && typeof origin.projectRoot === 'string') {
        prompt.reference_context = {
          projectRoot: origin.projectRoot,
          worktree: typeof origin.worktree === 'string' ? origin.worktree : null,
        }
      }
      break
    }
    case 'steerAccepted': {
      const value = asRecord(payload)
      const turn = activeTurn(session)
      const report = asRecord(value?.reportTrigger)
      if (!turn || !value || !report || typeof report.eventId !== 'string' ||
          typeof value.message !== 'string' ||
          session.messages.some((message) => message.id === report.eventId)) break
      session.messages.push({
        id: report.eventId,
        turn_id: turn.id,
        role: 'user',
        content: value.message,
        hidden: value.hidden === true,
        created_at: clock.nowSeconds(),
        streaming: false,
        report_trigger: report as ReportTrigger,
      })
      break
    }
    case 'queuedMessagesChanged': {
      // The daemon owns the agent-sourced slice of the follow-up queue — a
      // parked prompt appeared, delivered, or was cancelled. Composer-queued
      // entries pass through untouched.
      const value = asRecord(payload)
      if (!value || !Array.isArray(value.messages)) break
      session.queued_messages = mergeAgentQueuedMessages(
        session.queued_messages,
        value.messages as QueuedMessage[],
      )
      session.updated_at = clock.nowSeconds()
      break
    }
    case 'turnStarted': {
      if (session.turns.at(-1)?.interruption === 'you') break
      const turn = activeTurn(session)
      if (turn) {
        turn.provider_turn_started = true
        session.status = 'working'
      } else if (
        (session.provider === 'codex' || session.provider === 'claude')
        && !['connecting', 'working', 'waiting', 'background'].includes(session.status)
      ) {
        // Some providers start turns on their own: Codex goal continuation
        // pursues an active goal whenever the thread is idle, and Claude Code
        // re-enters the model once a backgrounded command, subagent or monitor
        // settles. Give the turn a transcript home — there is no user message
        // for it — so its work streams in instead of being dropped.
        session.turns.push({
          id: clock.randomUUID(),
          turn_count: session.turns.length + 1,
          status: 'running',
          provider_turn_started: true,
          provider_resume_at: null,
          started_at: clock.nowSeconds(),
          completed_at: null,
          checkpoint: null,
        })
        session.status = 'working'
      }
      break
    }
    case 'turnParked': {
      // The provider's reply ended while detached work it will wake the
      // session for still runs. The turn stays open for that wake; only the
      // streaming state settles.
      if (!activeTurn(session)) break
      finishStreamingMessages(session)
      completeActivities(session)
      session.status = 'background'
      break
    }
    case 'textItem': {
      const item = asRecord(payload)
      if (item && typeof item.id === 'string' && typeof item.text === 'string' && acceptsTurnOutput(session)) {
        appendText(session, item.text, clock, item.id, item.complete === true)
      }
      break
    }
    case 'textDelta':
      if (typeof payload === 'string' && acceptsTurnOutput(session)) {
        appendText(session, payload, clock)
      }
      break
    case 'reasoningDelta':
      if (typeof payload === 'string' && acceptsTurnOutput(session)) {
        appendReasoning(session, payload, clock)
      }
      break
    case 'activity': {
      const value = asRecord(payload)
      if (!acceptsTurnOutput(session) || !value || typeof value.title !== 'string') break
      upsertActivity(
        session,
        {
          id: clock.randomUUID(),
          source_id: typeof value.id === 'string' ? value.id : null,
          kind: isActivityKind(value.kind) ? value.kind : 'tool',
          title: value.title,
          detail: typeof value.detail === 'string' ? value.detail : null,
          arguments: null,
          output: null,
          image_urls: [],
          failed: false,
          complete: value.complete === true,
          file_changes: [],
          display_target: null,
          display_description: null,
          reasoning: null,
        },
        clock,
      )
      break
    }
    case 'richActivity':
      if (acceptsTurnOutput(session) && asRecord(payload)) {
        upsertActivity(session, payload as ActivityItem, clock)
      }
      break
    case 'permission': {
      const value = asRecord(payload)
      if (!value || typeof value.requestId !== 'string') break
      const parsed: PendingPermission = {
        requestId: value.requestId,
        title: typeof value.title === 'string' ? value.title : 'Permission required',
        detail: typeof value.detail === 'string' ? value.detail : '',
        titleI18n: asWireTranslation(value.titleI18n),
        detailI18n: asWireTranslation(value.detailI18n),
        options: Array.isArray(value.options)
          ? value.options.map(asPermissionOption).filter((o) => o !== null)
          : [],
      }
      // A daemon-owned request parks on the session, not the turn — it can
      // legitimately arrive as the turn ends, so the turn gate does not
      // apply, and it renders pinned rather than folding away with it.
      if (
        parsed.requestId.startsWith(AGENT_RENAME_REQUEST_PREFIX) ||
        parsed.requestId.startsWith(AGENT_ARCHIVE_REQUEST_PREFIX) ||
        parsed.requestId.startsWith(PLAN_FINALIZE_REQUEST_PREFIX)
      ) {
        result.daemonRequest = parsed
        session.status = 'waiting'
        break
      }
      if (!acceptsTurnOutput(session)) break
      result.permission = parsed
      session.status = 'waiting'
      break
    }
    case 'requestSettled': {
      const value = asRecord(payload)
      if (value && typeof value.requestId === 'string') {
        result.settledRequestId = value.requestId
      }
      // A `waiting` session with no open turn was only held by a daemon
      // request — provider permissions can't arrive there. The settle means
      // the blocker is gone, so drop back to idle rather than hanging on a
      // status nothing else will clear.
      if (session.status === 'waiting' && !activeTurn(session)) {
        session.status = 'idle'
      }
      break
    }
    case 'userInputRequested': {
      const value = asRecord(payload)
      if (!acceptsTurnOutput(session) || !value || typeof value.requestId !== 'string') break
      const questions = Array.isArray(value.questions)
        ? value.questions.map(asUserInputQuestion).filter((question) => question !== null)
        : []
      if (!questions.length) break
      result.userInput = { requestId: value.requestId, questions }
      session.status = 'waiting'
      break
    }
    case 'usageUpdated': {
      const value = asRecord(payload)
      if (!value) break
      const previous = session.context_usage ?? { tokens: 0, window: null }
      session.context_usage = {
        tokens:
          typeof value.contextTokens === 'number' ? value.contextTokens : previous.tokens,
        window:
          typeof value.contextWindow === 'number'
            ? value.contextWindow
            : previous.window,
      }
      break
    }
    case 'goalUpdated': {
      if (session.thread_goal?.managedId) break
      // Conversation meta like usage: it applies regardless of turn state,
      // and `null` means the provider cleared the goal.
      const goal = asThreadGoal(payload)
      if (goal && session.messages.length === 0) {
        // A goal-first task is named after its objective until the provider
        // reports a better title.
        setTitleFromPrompt(session, goal.objective)
      }
      session.thread_goal = goal
      break
    }
    case 'turnCancelled': {
      const turn = activeTurn(session)
      if (!turn) break
      const needsNotice = !session.messages.some(
        (message) => message.turn_id === turn.id && message.role === 'assistant',
      )
      // The settled signal starts queued follow-ups in clients. A user
      // Stop closes this turn without draining that queue.
      settleTurn(session, 'interrupted', 'Stopped', clock)
      turn.interruption = 'you'
      session.status = 'idle'
      const notice = session.messages.at(-1)
      if (needsNotice && notice) {
        notice.notice = { type: 'status', kind: 'stopped' }
      }
      result.permission = null
      result.userInput = null
      break
    }
    case 'turnFinished': {
      const value = asRecord(payload)
      const success = value?.success === true
      const turn = activeTurn(session)
      result.settled = settleTurn(
        session,
        success ? 'completed' : 'failed',
        typeof value?.summary === 'string' ? value.summary : null,
        clock,
        success && !!turn && session.messages.some((message) =>
          message.turn_id === turn.id &&
          (message.notice?.type === 'bossDecision' ||
            message.report_trigger?.kind === 'blocker' ||
            message.report_trigger?.kind === 'finishedWithBlocker'),
        ),
      )
      result.permission = null
      result.userInput = null
      break
    }
    case 'localizedError': {
      const value = asRecord(payload)
      if (!value || typeof value.message !== 'string') break
      result.error = value.message
      result.errorI18n = asWireTranslation(value.i18n)
      failTurn(session, value.message, clock)
      break
    }
    case 'localizedNotice': {
      const value = asRecord(payload)
      if (!value || typeof value.message !== 'string') break
      result.error = value.message
      result.errorI18n = asWireTranslation(value.i18n)
      break
    }
    case 'error': {
      if (typeof payload !== 'string') break
      result.error = payload
      failTurn(session, payload, clock)
      break
    }
    case 'processExited':
      result.settled = settleTurn(
        session,
        'failed',
        processExitError ?? 'The agent exited before responding.',
        clock,
      )
      result.permission = null
      result.daemonRequest = null
      result.userInput = null
      result.removeRuntime = true
      break
    default:
      break
  }

  session.updated_at = clock.nowSeconds()
  return result
}

function asUserInputQuestion(value: unknown): PendingUserInput['questions'][number] | null {
  const question = asRecord(value)
  if (!question || typeof question.id !== 'string' || typeof question.question !== 'string') {
    return null
  }
  return {
    id: question.id,
    header: typeof question.header === 'string' ? question.header : 'Question',
    question: question.question,
    options: Array.isArray(question.options)
      ? question.options.flatMap((value) => {
          const option = asRecord(value)
          return option && typeof option.label === 'string'
            ? [{
                label: option.label,
                ...(typeof option.description === 'string'
                  ? { description: option.description }
                  : {}),
              }]
            : []
        })
      : [],
    multiSelect: question.multiSelect === true,
  }
}

/** A running turn that already has a user message is the submitter's own
 * turn, or one hydrated after the submission was saved: leave it. A running
 * turn without one is a provider-started turn this client was following, and
 * the submission is its prompt. Otherwise open the turn here as the submitter
 * did, under the submitter's ids. */
function adoptSubmittedPrompt(
  session: AgentSession,
  message: string,
  turnId: string,
  messageId: string,
  sentByTask: string | null,
  hidden: boolean,
  clock: ReducerClock,
) {
  const now = clock.nowSeconds()
  // The daemon reuses a mirrored queue entry's id as the delivered
  // message's id, so a parked agent chip converts into this turn's prompt
  // even if its queue-change event was missed.
  session.queued_messages = (session.queued_messages ?? []).filter(
    (queued) => queued.id !== messageId,
  )
  const active = activeTurn(session)
  if (active) {
    const hasPrompt = session.messages.some(
      (candidate) => candidate.turn_id === active.id && candidate.role === 'user',
    )
    if (hasPrompt) return
    session.messages.push({
      id: messageId,
      turn_id: active.id,
      role: 'user',
      content: message,
      sent_by_task: sentByTask,
      hidden,
      created_at: now,
      streaming: false,
    })
    return
  }
  // A hidden prompt is provider-facing text, not a user draft — the title
  // keeps the words a human actually typed.
  if (!hidden) setTitleFromPrompt(session, message)
  session.turns.push({
    id: turnId,
    turn_count: session.turns.length + 1,
    status: 'running',
    provider_turn_started: false,
    provider_resume_at: null,
    started_at: now,
    completed_at: null,
    checkpoint: null,
  })
  session.messages.push({
    id: messageId,
    turn_id: turnId,
    role: 'user',
    content: message,
    sent_by_task: sentByTask,
    hidden,
    created_at: now,
    streaming: false,
  })
  session.status = 'connecting'
  session.last_reply_at = now
}

function appendText(session: AgentSession, delta: string, clock: ReducerClock, itemId?: string, complete = false) {
  if (!delta && !complete) return
  completeReasoning(session)
  const turnId = activeTurn(session)?.id ?? null
  const previous = session.messages.at(-1)
  const existing = itemId
    ? session.messages.find((message) =>
        message.turn_id === turnId && message.role === 'assistant' && message.provider_item_id === itemId)
    : previous?.role === 'assistant' && previous.streaming && !previous.provider_item_id && previous.turn_id === turnId
      ? previous
      : undefined
  if (existing) {
    if (delta) existing.content = complete ? delta : existing.content + delta
    existing.streaming = !complete
  } else if (delta) {
    if (previous?.role === 'assistant') previous.streaming = false
    session.messages.push({
      id: clock.randomUUID(),
      turn_id: turnId,
      provider_item_id: itemId,
      role: 'assistant',
      content: delta,
      created_at: clock.nowSeconds(),
      streaming: !complete,
    })
  }
}

function appendReasoning(session: AgentSession, delta: string, clock: ReducerClock) {
  if (!delta.trim() && !lastReasoning(session)) return
  finishStreamingMessages(session)
  const existing = lastReasoning(session)
  if (existing && !existing.activity.complete) {
    existing.activity.reasoning!.content += delta
    existing.activity.reasoning!.finished_at_ms = clock.nowMillis()
    return
  }
  const now = clock.nowMillis()
  pushActivity(session, {
    id: clock.randomUUID(),
    source_id: null,
    kind: 'reasoning',
    title: 'Reasoning',
    detail: null,
    arguments: null,
    output: null,
    image_urls: [],
    failed: false,
    complete: false,
    file_changes: [],
    display_target: null,
    display_description: null,
    reasoning: { content: delta, started_at_ms: now, finished_at_ms: now },
  })
}

function upsertActivity(
  session: AgentSession,
  incoming: ActivityItem,
  _clock: ReducerClock,
) {
  for (const block of [...session.transcript_blocks].reverse()) {
    if (incoming.kind === 'search' && block.turn_id !== (activeTurn(session)?.id ?? null)) continue
    const activities = ensureActivities(block)
    const matching = [...activities].reverse().find((activity) =>
      incoming.source_id
        ? activity.source_id === incoming.source_id
        : activity.title === incoming.title && !activity.complete,
    )
    if (!matching) continue
    Object.assign(matching, {
      ...incoming,
      id: matching.id,
      tool_name: incoming.tool_name ?? matching.tool_name,
      mcp_server: incoming.mcp_server ?? matching.mcp_server,
      detail: incoming.detail ?? matching.detail,
      arguments: incoming.arguments ?? matching.arguments,
      output: incoming.output ?? matching.output,
      image_urls: incoming.image_urls?.length ? incoming.image_urls : matching.image_urls,
      file_changes: incoming.file_changes?.length
        ? incoming.file_changes
        : matching.file_changes,
      display_target: incoming.display_target ?? matching.display_target,
      display_description: incoming.display_description ?? matching.display_description,
      reasoning: incoming.reasoning ?? matching.reasoning,
    })
    return
  }
  finishStreamingMessages(session)
  completeReasoning(session)
  pushActivity(session, incoming)
}

function pushActivity(session: AgentSession, activity: ActivityItem) {
  const afterMessage = session.messages.length
  const turnId = activeTurn(session)?.id ?? null
  const last = session.transcript_blocks.at(-1)
  if (last && last.after_message === afterMessage && last.turn_id === turnId) {
    ensureActivities(last).push(activity)
    return
  }
  session.transcript_blocks.push({
    after_message: afterMessage,
    turn_id: turnId,
    content: { kind: 'activities', data: [activity] },
  })
}

function settleTurn(
  session: AgentSession,
  status: TurnStatus,
  fallback: string | null,
  clock: ReducerClock,
  quietCoordination = false,
): boolean {
  finishStreamingMessages(session)
  completeActivities(session)
  const turn = activeTurn(session)
  if (!turn) return false
  const hasAssistant = session.messages.some(
    (message) => message.turn_id === turn.id && message.role === 'assistant',
  )
  if (!hasAssistant && !quietCoordination) {
    session.messages.push({
      id: clock.randomUUID(),
      turn_id: turn.id,
      role: 'assistant',
      content:
        fallback ??
        (status === 'completed'
          ? 'The turn completed without a text response.'
          : 'The turn stopped before a response.'),
      created_at: clock.nowSeconds(),
      streaming: false,
    })
  }
  turn.status = status
  turn.completed_at = clock.nowSeconds()
  session.last_reply_at = turn.completed_at
  session.status = status === 'completed' ? 'idle' : 'failed'
  return true
}

function finishStreamingMessages(session: AgentSession) {
  for (const message of session.messages) {
    if (message.role === 'assistant') message.streaming = false
  }
}

function completeReasoning(session: AgentSession) {
  const reasoning = lastReasoning(session)
  if (reasoning) reasoning.activity.complete = true
}

function completeActivities(session: AgentSession) {
  for (const block of session.transcript_blocks) {
    for (const activity of ensureActivities(block)) activity.complete = true
  }
}

function lastReasoning(session: AgentSession) {
  const block = session.transcript_blocks.at(-1)
  const activity = block ? ensureActivities(block).at(-1) : undefined
  return activity?.reasoning ? { activity } : null
}

export function activitiesForBlock(block: TranscriptBlock): ActivityItem[] {
  if (block.content.kind === 'activities') return block.content.data.filter((activity) => !isContextCompaction(activity))
  const reasoning = block.content.data
  return [
    {
      id: `legacy-reasoning-${block.after_message}`,
      source_id: null,
      kind: 'reasoning',
      title: 'Reasoning',
      detail: null,
      arguments: null,
      output: null,
      image_urls: [],
      failed: false,
      complete: true,
      file_changes: [],
      display_target: null,
      display_description: null,
      reasoning,
    },
  ]
}

function ensureActivities(block: TranscriptBlock): ActivityItem[] {
  if (block.content.kind === 'activities') return block.content.data
  const activities = activitiesForBlock(block)
  block.content = { kind: 'activities', data: activities }
  return activities
}

function asThreadGoal(payload: unknown): ThreadGoal | null {
  const value = asRecord(payload)
  if (!value || typeof value.objective !== 'string' || typeof value.status !== 'string') {
    return null
  }
  return value as unknown as ThreadGoal
}

/** Mirror of Rust's `strip_injected_prompt_blocks`. Providers can echo injected
 * prompt text as their title or truncate it inside a block. */
function stripInjectedPromptBlocks(text: string) {
  let cleaned = text
  let before = -1
  while (cleaned.length !== before) {
    before = cleaned.length
    for (const tag of [
      'project-map',
      'project-memory',
      'goddard-agent',
      'goddard-provider-context',
      'goddard-boss-context',
      'goddard-instruction-pins',
      'boss-persona',
      'goddard-counsel',
      'goddard-counsel-recent-sessions',
    ]) {
      const open = `<${tag}>`
      const close = `</${tag}>`
      for (;;) {
        const start = cleaned.indexOf(open)
        if (start === -1) break
        const end = cleaned.indexOf(close, start)
        if (end === -1) {
          if (!cleaned.slice(0, start).trim()) cleaned = cleaned.slice(0, start)
          break
        }
        cleaned = cleaned.slice(0, start) + cleaned.slice(end + close.length)
      }
    }
  }
  return cleaned.trim()
}

/** Mirror of Rust's prompt-derived fallback, limited to seven words and 54 characters. */
export function promptTitle(prompt: string): string | null {
  let title = stripInjectedPromptBlocks(prompt).split(/\s+/u).filter(Boolean).slice(0, 7).join(' ')
  if (!title) return null
  if ([...title].length > 54) title = `${[...title].slice(0, 53).join('')}…`
  return title
}

function setTitleFromPrompt(session: AgentSession, prompt: string) {
  if (session.messages.length > 0 || session.title !== 'New task' || session.auto_title) return
  const title = promptTitle(prompt)
  if (!title) return
  session.auto_title = title
  session.auto_title_is_prompt = true
}

function activeTurn(session: AgentSession) {
  const turn = session.turns.at(-1)
  return turn?.status === 'running' ? turn : undefined
}

function acceptsTurnOutput(session: AgentSession) {
  return Boolean(
    activeTurn(session)
      && ['connecting', 'working', 'waiting', 'background'].includes(session.status),
  )
}

function isActivityKind(value: unknown): value is ActivityKind {
  return (
    typeof value === 'string' &&
    [
      'reasoning',
      'command',
      'fileChange',
      'fileRead',
      'fileSearch',
      'fileList',
      'search',
      'plan',
      'tool',
    ].includes(value)
  )
}

function asPermissionOption(
  value: unknown,
): { id: string; label: string; labelI18n?: WireTranslation; allow: boolean } | null {
  const option = asRecord(value)
  if (!option
    || typeof option.id !== 'string'
    || typeof option.label !== 'string'
    || typeof option.allow !== 'boolean') {
    return null
  }
  return {
    id: option.id,
    label: option.label,
    labelI18n: asWireTranslation(option.labelI18n),
    allow: option.allow,
  }
}

function asRecord(value: unknown): Record<string, unknown> | null {
  return value !== null && typeof value === 'object' && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null
}

function clone<T>(value: T): T {
  return JSON.parse(JSON.stringify(value)) as T
}

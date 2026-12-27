import type { AgentSession, PromptConfiguration, QueuedMessage } from './generated'

/** Adopt acknowledged metadata without replacing a loaded transcript with a list row. */
export function reconcileSavedSession(local: AgentSession, saved?: AgentSession): AgentSession {
  if (!saved) return local
  const metadata = (saved.metadata_revision ?? 0) < (local.metadata_revision ?? 0) ? local : saved
  if (saved.detail_loaded !== false && metadata === saved) return saved
  return {
    ...(saved.detail_loaded === false ? local : saved),
    metadata_revision: metadata.metadata_revision,
    provider: metadata.provider,
    runtime_mode: metadata.runtime_mode,
    model: metadata.model,
    reasoning_effort: metadata.reasoning_effort,
    service_tier: metadata.service_tier,
    context_window: metadata.context_window,
    auto_route: metadata.auto_route,
    route_decision: metadata.route_decision,
    title: metadata.title,
    auto_title: metadata.auto_title,
    auto_title_is_prompt: metadata.detail_loaded !== false
      ? metadata.auto_title_is_prompt
      : local.auto_title === metadata.auto_title && local.auto_title_is_prompt,
    agent_rename_allowed: metadata.agent_rename_allowed,
    pinned_at: metadata.pinned_at,
    archived_at: metadata.archived_at,
    dormant_at: metadata.dormant_at,
    dormant_exempt_until: metadata.dormant_exempt_until,
    updated_at: metadata.updated_at,
  }
}

/** Snapshot the user-selected settings when a prompt is admitted. */
export function promptConfigurationForSession(session: AgentSession): PromptConfiguration {
  return {
    provider: session.provider,
    options: {
      mode: session.runtime_mode,
      model: session.model ?? null,
      reasoningEffort: session.reasoning_effort ?? null,
      serviceTier: session.service_tier ?? null,
      contextWindow: session.context_window ?? null,
    },
  }
}

export function taskEnvironment(task: Pick<AgentSession, 'environment' | 'sandboxed'>) {
  const environment = task.environment ?? 'local'
  return environment === 'local' && task.sandboxed ? 'sandbox' : environment
}

/** Refresh live transcript state without silently changing a prompt's selected options. */
export function sameSessionRuntimeOptions(left: AgentSession, right: AgentSession): boolean {
  return left.provider === right.provider
    && left.runtime_mode === right.runtime_mode
    && taskEnvironment(left) === taskEnvironment(right)
    && (left.model ?? null) === (right.model ?? null)
    && (left.reasoning_effort ?? null) === (right.reasoning_effort ?? null)
    && (left.service_tier ?? null) === (right.service_tier ?? null)
    && (left.context_window ?? null) === (right.context_window ?? null)
    && (left.agent_preset ?? null) === (right.agent_preset ?? null)
}

/** Whether the session has a provider conversation whose provider must be preserved. */
export function sessionProviderLocked(session: AgentSession): boolean {
  return session.detail_loaded === false
    || Boolean(session.provider_cursor)
    || Boolean(session.provider_session_id)
    || session.messages.some((message) => message.role === 'user')
    || session.turns.some((turn) => turn.provider_turn_started)
}

/** The current turn can still consume a steer before its final text settles. */
export function sessionAcceptsImmediateSteer(session: AgentSession): boolean {
  const turn = session.turns.at(-1)
  return (session.status === 'working' || session.status === 'waiting' || session.status === 'background')
    && turn?.status === 'running'
    && turn.provider_turn_started === true
    && !(session.messages.at(-1)?.role === 'assistant' && session.messages.at(-1)?.streaming)
}

/** Whether this queue entry is a parked steer: a steer the provider could
 * not take mid-turn waits in the follow-up queue behind a transcript
 * preview — the user message carrying the entry's id. That preview renders
 * at the transcript's end, so the entry stays out of the queue card.
 * Mirrors `queued_message_is_pending_steer` in src/app/runtime.rs. */
export function queuedMessageIsPendingSteer(session: AgentSession, queued: QueuedMessage): boolean {
  return session.messages.some((message) => message.id === queued.id)
}

/** Append a parked steer's transcript preview — a user message carrying the
 * queue entry's id — mirroring `append_queued_steer_preview` in
 * src/app/runtime.rs. Hidden entries and already-previewed ids no-op. */
export function appendQueuedSteerPreview(
  session: AgentSession,
  queued: QueuedMessage,
): AgentSession {
  if (queued.hidden || session.messages.some((message) => message.id === queued.id)) {
    return session
  }
  return {
    ...session,
    messages: [
      ...session.messages,
      {
        id: queued.id,
        turn_id: null,
        role: 'user' as const,
        content: queued.content,
        display_content: queued.display_content,
        atoms: queued.atoms,
        attachments: queued.attachments,
        created_at: queued.created_at,
        streaming: false,
      },
    ],
  }
}

/** Move a durable queued steer's preview into its provider-accepted turn
 * without changing its id or losing attachment presentation. */
export function acceptQueuedSteerPreview(
  session: AgentSession,
  queuedId: string,
  content: string,
  turnId: string | null,
): AgentSession {
  const queued = session.queued_messages?.find((message) => message.id === queuedId)
  const index = session.messages.findIndex((message) => message.id === queuedId)
  const preview = index >= 0 ? session.messages[index] : undefined
  const accepted = {
    id: queuedId,
    turn_id: turnId,
    role: 'user' as const,
    content,
    display_content: queued?.display_content ?? preview?.display_content ?? null,
    atoms: queued?.atoms ?? preview?.atoms ?? [],
    attachments: queued?.attachments ?? preview?.attachments ?? [],
    created_at: preview?.created_at ?? queued?.created_at ?? Math.floor(Date.now() / 1_000),
    streaming: false,
  }
  return {
    ...session,
    messages: index >= 0
      ? session.messages.map((message, current) => current === index ? accepted : message)
      : [...session.messages, accepted],
    queued_messages: (session.queued_messages ?? []).filter((message) => message.id !== queuedId),
  }
}

/** Drop a follow-up queue entry together with its parked-steer preview —
 * the preview message exists only while the entry is parked, so removal,
 * edit pull-back, and drain all clear both lists. Mirrors the paired
 * `queued_messages`/`messages` retains in src/app/runtime.rs. */
export function dropQueuedMessage(session: AgentSession, messageId: string): AgentSession {
  return {
    ...session,
    messages: session.messages.filter((message) => message.id !== messageId),
    queued_messages: (session.queued_messages ?? []).filter((queued) => queued.id !== messageId),
  }
}

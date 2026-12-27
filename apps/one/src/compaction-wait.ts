import {
  isContextCompaction,
  type ActivityItem,
  type AgentSession,
  type SequencedEvent,
} from '@waku/client'

// Session-local evidence for the transcript's advisory "possible" hint.
// Only live prompt submissions start a monotonic clock. Snapshots never do.
export type CompactionWait = {
  provider: AgentSession['provider']
  model: AgentSession['model']
  effort: AgentSession['reasoning_effort']
  validUsage: boolean
  samples: readonly number[]
  prompt?: {
    id: string
    start: number
    usage: AgentSession['context_usage']
    deadline?: number
    finished?: boolean
    likely?: boolean
  }
}

function threshold(samples: readonly number[]) {
  if (samples.length < 5) return 60000
  const sorted = [...samples].sort((a, b) => a - b)
  return Math.max(30000, 3 * sorted[Math.floor(sorted.length / 2)]!)
}

export function observeWait(
  previous: CompactionWait | undefined,
  session: AgentSession,
  event: SequencedEvent,
  now: number,
): CompactionWait {
  const { provider, model, reasoning_effort: effort, runtime_event_cursor: cursor } = session
  const replaced = cursor && (cursor.epoch !== event.epoch || cursor.runtime_id !== event.runtimeId)
  const state: CompactionWait =
    previous &&
    !replaced &&
    previous.provider === provider &&
    previous.model === model &&
    previous.effort === effort
      ? previous
      : { provider, model, effort, validUsage: !previous, samples: [] }
  const { kind, payload } = event.event
  const data = payload && typeof payload === 'object' ? (payload as Record<string, unknown>) : {}
  const { prompt } = state
  switch (kind) {
    case 'promptSubmitted': {
      const id = data.turnId
      const turn = session.turns.at(-1)
      if (
        typeof id !== 'string' ||
        id === prompt?.id ||
        (turn?.status === 'running' && turn.id !== id)
      )
        return state
      const usage = state.validUsage ? session.context_usage : null
      const near =
        usage?.window &&
        usage.window > 0 &&
        usage.tokens <= usage.window &&
        usage.tokens >= Math.floor(usage.window * 0.85)
      return {
        ...state,
        prompt: {
          id,
          start: now,
          usage,
          deadline: near ? now + threshold(state.samples) : undefined,
        },
      }
    }
    case 'configActivated':
      if (
        data.provider !== provider ||
        (data.model ?? null) !== (model ?? null) ||
        (data.reasoningEffort ?? null) !== (effort ?? null)
      )
        return { ...state, validUsage: false, samples: [], prompt: undefined }
      return { ...state, prompt: undefined }
    case 'connected':
    case 'turnCancelled':
    case 'turnParked':
    case 'runtimeLost':
    case 'processExited':
    case 'error':
    case 'localizedError':
      return prompt ? { ...state, prompt: undefined } : state
    case 'usageUpdated': {
      const tokens = data.contextTokens
      const next =
        typeof tokens === 'number' && !state.validUsage ? { ...state, validUsage: true } : state
      if (!prompt?.usage || prompt.finished) return next
      if (typeof data.contextWindow === 'number' && data.contextWindow !== prompt.usage.window)
        return { ...next, prompt: undefined }
      // A large drop after the stall is evidence for the separate usage
      // panel. The transcript stops showing the speculative waiting label.
      const before = prompt.usage.tokens
      if (
        prompt.deadline != null &&
        now >= prompt.deadline &&
        typeof tokens === 'number' &&
        tokens > 0 &&
        before - tokens >= 8000 &&
        tokens <= before * 0.75
      )
        return { ...next, prompt: { ...prompt, finished: true, likely: true } }
      return next
    }
    case 'turnFinished':
      return prompt ? { ...state, prompt: { ...prompt, finished: true } } : state
    case 'richActivity':
      if (isContextCompaction(data as unknown as ActivityItem))
        return { ...state, prompt: undefined }
      break
    case 'textDelta':
    case 'reasoningDelta':
      if (typeof payload !== 'string' || !payload.trim()) return state
      break
    case 'activity':
    case 'permission':
    case 'userInputRequested':
      break
    default:
      return state
  }
  if (!prompt || prompt.finished) return state
  const delayed = prompt.deadline != null && now >= prompt.deadline
  return {
    ...state,
    prompt: { ...prompt, finished: true },
    samples: delayed
      ? state.samples
      : [...state.samples.slice(-19), Math.max(0, now - prompt.start)],
  }
}

export function waitDeadline(state: CompactionWait | undefined, turnId: string | undefined) {
  const prompt = state?.prompt
  return prompt && !prompt.finished && prompt.id === turnId ? prompt.deadline : undefined
}

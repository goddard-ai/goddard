import type { PresentedRow } from './transcript-tail'

export type SentPrompt = { messageId: string; turnId: string; hidden: boolean }
export type Landing = 'hold' | 'tail' | 'top'
type Listener = {
  submitting: (prompt: SentPrompt, resume?: 'top' | 'tail') => void
  accepted?: (prompt: SentPrompt) => void
}
const listeners = new WeakMap<object, Map<string, Listener>>()
type Handoff = { prompt: SentPrompt; at: number; mode?: 'top' | 'tail' }
const handoffs = new WeakMap<object, Map<string, Handoff>>()

// Draft activation and returning from a historical page both mount a new list.
// Keep only the IDs needed for that transition, never the submitted text.
export function handoffPrompt(client: object, task: string, prompt: SentPrompt, mode?: 'top' | 'tail') {
  let pending = handoffs.get(client)
  if (!pending) handoffs.set(client, (pending = new Map()))
  const at = Date.now()
  for (const [id, entry] of pending) if (at - entry.at >= 30_000) pending.delete(id)
  pending.set(task, { prompt, mode, at })
}

// Capture reader intent before a local or SSH daemon can publish the new turn.
// Merely receiving another client's history or reconnecting is never a send.
export function promptSubmitted(client: object, task: string, prompt: SentPrompt, first: boolean) {
  const listener = listeners.get(client)?.get(task)
  handoffs.get(client)?.delete(task)
  if (listener) listener.submitting(prompt)
  else if (first) handoffPrompt(client, task, prompt)
  return () => {
    if (listener && listeners.get(client)?.get(task) === listener) listener.accepted?.(prompt)
  }
}
export function watchPromptSubmissions(
  client: object,
  task: string,
  submitting: Listener['submitting'],
  accepted?: Listener['accepted'],
) {
  let tasks = listeners.get(client)
  if (!tasks) listeners.set(client, (tasks = new Map()))
  const listener = { submitting, accepted }
  tasks.set(task, listener)
  const pending = handoffs.get(client)?.get(task)
  if (pending) {
    handoffs.get(client)?.delete(task)
    if (Date.now() - pending.at < 30_000) submitting(pending.prompt, pending.mode)
  }
  return () => {
    if (tasks.get(task) === listener) tasks.delete(task)
  }
}

export function promptLanding(
  settings: { compactOnSend: boolean; keepScrollOnSend: boolean },
  hidden: boolean,
  atTail: boolean | undefined,
  scrolled: boolean,
  watchesLatest: boolean,
): Landing {
  if (settings.keepScrollOnSend && !watchesLatest && (atTail === undefined ? scrolled : !atTail))
    return 'hold'
  return hidden || settings.compactOnSend ? 'tail' : 'top'
}

export function sentPromptIndex(rows: readonly PresentedRow[], prompt: SentPrompt) {
  return rows.findLastIndex(
    (row) =>
      row.kind === 'message' &&
      row.message.role === 'user' &&
      row.message.id === prompt.messageId &&
      row.message.turn_id === prompt.turnId,
  )
}

// Summing measured heights avoids depending on stale y coordinates when rows
// are prepended. Once the viewport fills, no older measurements are needed.
export function promptEndSpace(
  keys: readonly string[],
  start: number,
  frames: ReadonlyMap<string, { height: number }>,
  viewport: number,
  previous?: number,
) {
  if (start < 0 || start >= keys.length) return 0
  if (viewport <= 0) return previous
  let remaining = viewport
  let missing = false
  for (let i = keys.length - 1; i >= start; i--) {
    const frame = frames.get(keys[i]!)
    if (!frame) missing = true
    else remaining -= frame.height
    if (remaining <= 0) return 0
  }
  return missing ? previous : remaining
}

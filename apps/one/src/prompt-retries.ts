import type { AgentSession, Message } from '@waku/client'
import type { TranscriptRow } from './transcript-rows'

// The daemon retains failed attempts. Pair the two user messages explicitly
// so manually repeating a prompt never hides an earlier conversation.
type Retry = [session: string, original: string, replacement: string]
const key = 'goddard.one.promptRetries.v1'
const limit = 256

function load(): Retry[] {
  try {
    const rows = JSON.parse(globalThis.localStorage?.getItem(key) ?? '[]')
    if (Array.isArray(rows))
      return rows
        .slice(-limit)
        .filter(
          (row) =>
            Array.isArray(row) &&
            row.length === 3 &&
            row.every(
              (value) => typeof value === 'string' && value.length > 0 && value.length <= 128,
            ),
        )
  } catch {
    // A missing presentation hint leaves both historical messages visible.
  }
  return []
}

const saved = load()
const temporary: Retry[] = []

export function recordRetry(task: AgentSession, original: Message, replacement: string) {
  if (original.hidden) return
  const rows = task.incognito ? temporary : saved
  rows.push([task.id, original.id, replacement])
  if (rows.length > limit) rows.shift()
  if (!task.incognito) {
    try {
      globalThis.localStorage?.setItem(key, JSON.stringify(rows))
    } catch {
      // Storage is optional. Delivery recovery is handled by the send journal.
    }
  }
}

export function foldRetries(session: string, rows: TranscriptRow[], turns?: AgentSession['turns']) {
  if (!turns?.length || (!saved.length && !temporary.length)) return rows
  const pairs = new Map<string, string>()
  for (const source of [saved, temporary])
    for (const [task, original, replacement] of source)
      if (task === session) pairs.set(replacement, original)
  if (!pairs.size) return rows
  const visible: TranscriptRow[] = []
  for (const row of rows) {
    const original =
      row.kind === 'message' && row.message.role === 'user' && pairs.get(row.message.id)
    if (original) {
      let i = visible.length - 1
      const previous = visible[i]
      if (
        previous?.kind === 'message' &&
        previous.message.notice?.type === 'status' &&
        [
          'stopped',
          'stoppedBeforeResponse',
          'startFailed',
          'error',
          'interrupted',
          'exited',
          'stoppedWithReason',
        ].includes(previous.message.notice.kind)
      )
        i--
      const prior = visible[i]
      if (
        prior?.kind === 'message' &&
        prior.message.role === 'user' &&
        prior.message.id === original &&
        (i === visible.length - 1 ||
          (previous?.kind === 'message' && previous.message.turn_id === prior.message.turn_id))
      ) {
        const turn = turns.find((turn) => turn.id === prior.message.turn_id)
        if (
          turn &&
          !turn.provider_turn_started &&
          (turn.status === 'failed' || turn.status === 'interrupted')
        )
          visible.length = i
      }
    }
    visible.push(row)
  }
  return visible
}

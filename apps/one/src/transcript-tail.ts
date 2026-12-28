import {
  formatWorkingElapsed,
  type AgentSession,
  type AgentTurn,
  type QueuedMessage,
} from '@waku/client'
import type { DisplayRow } from './transcript-folds'

export type WorkingRow = {
  kind: 'working'
  key: string
  sessionId: string
  phase: 'sending' | 'background' | 'working'
  startedAt: number
  fading?: boolean
  setup?: string
  waitUntil?: number
}
export type PresentedRow = DisplayRow | WorkingRow | import('./counsel').AdviceRow

export function workingRow(
  sessionId: string,
  status: AgentSession['status'],
  turn?: AgentTurn,
  setup?: string,
  waitUntil?: number,
): WorkingRow | null {
  if (
    !turn ||
    turn.status !== 'running' ||
    !['connecting', 'working', 'waiting', 'background'].includes(status)
  )
    return null
  return {
    kind: 'working',
    key: 'working-' + turn.id,
    sessionId,
    setup,
    waitUntil,
    phase:
      status === 'background' ? 'background' : turn.provider_turn_started ? 'working' : 'sending',
    startedAt: turn.provider_started_at ?? turn.started_at,
  }
}

export function workingLabel(row: WorkingRow, nowSeconds: number, monotonicMs = performance.now()) {
  if (row.setup) return row.setup
  if (row.phase === 'background') return 'Waiting for background tasks'
  if (row.waitUntil != null && monotonicMs >= row.waitUntil)
    return 'Waiting · provider may be compacting'
  if (row.phase === 'sending') return 'Sending prompt…'
  return 'Working for ' + formatWorkingElapsed(Math.max(0, nowSeconds - row.startedAt))
}

// A message carrying a queue ID is the parked steer's preview. Only move such
// messages. An ordinary queued follow-up stays in the composer until dispatched.
export function transcriptTail(
  rows: DisplayRow[],
  queued: readonly QueuedMessage[],
  previews: readonly QueuedMessage[],
  indicator: WorkingRow | null,
  hasMoreAfter: boolean,
): PresentedRow[] {
  if (hasMoreAfter || (!queued.length && !previews.length && !indicator)) return rows
  const queuedIds = new Set(queued.map((message) => message.id))
  const seen = new Set<string>()
  const flow: PresentedRow[] = []
  const parked: DisplayRow[] = []
  for (const row of rows) {
    if (row.kind === 'message') {
      seen.add(row.message.id)
      if (queuedIds.has(row.message.id)) {
        parked.push(row)
        continue
      }
    }
    flow.push(row)
  }
  if (indicator) flow.push(indicator)
  flow.push(...parked)
  for (const preview of previews) {
    if (preview.hidden || seen.has(preview.id)) continue
    seen.add(preview.id)
    flow.push({
      kind: 'message',
      key: 'message-' + preview.id,
      partial: false,
      message: {
        id: preview.id,
        turn_id: null,
        role: 'user',
        content: preview.content,
        display_content: preview.display_content,
        atoms: preview.atoms,
        attachments: preview.attachments,
        created_at: preview.created_at,
        streaming: false,
      },
    })
  }
  return flow
}

import { formatDuration, turnAnswerStart, type AgentTurn } from '@waku/client'
import type { TranscriptRow } from './transcript-rows'

export type TurnFold = { kind: 'turn-fold'; key: string; turn: AgentTurn; entryId?: string }
export type DisplayRow = TranscriptRow | TurnFold

export function foldLabel(turn: AgentTurn) {
  const start = turn.provider_started_at ?? turn.started_at
  const duration = formatDuration(
    Math.max(1, (turn.completed_at ?? Math.floor(Date.now() / 1000)) - start),
  )
  if (turn.status !== 'interrupted') return 'Worked for ' + duration
  return turn.interruption && turn.interruption !== 'you'
    ? 'Interrupted after ' + duration
    : 'You stopped after ' + duration
}

function durable(row: TranscriptRow) {
  return (
    row.kind === 'activity-group' &&
    row.items.some(
      ({ activity }) =>
        activity.tool_name === 'memory_record' || activity.tool_name === 'boss_summon',
    )
  )
}

// A turn may span user steers and system notices. Only response rows participate
// in finding its trailing answer. Keep the raw rows available for find and restore.
export function turnFolds(
  rows: TranscriptRow[],
  turns: readonly AgentTurn[],
  partialEnd?: string | null,
) {
  const groups = new Map<string, TranscriptRow[]>()
  for (const row of rows) {
    if (row.kind === 'report') continue
    const id =
      row.kind === 'message'
        ? row.message.role === 'assistant'
          ? row.message.turn_id
          : null
        : row.turnId
    if (!id) continue
    const group = groups.get(id)
    if (group) group.push(row)
    else groups.set(id, [row])
  }
  const anchors = new Map<string, TurnFold>()
  const owners = new Map<string, string>()
  for (const turn of turns) {
    if (turn.status === 'running' || turn.id === partialEnd) continue
    const group = groups.get(turn.id)
    if (!group) continue
    const end = turnAnswerStart(
      group,
      (row) => row.kind === 'message' && !!row.message.content.trim(),
    )
    let anchored = false
    for (let index = 0; index < end; index++) {
      const row = group[index]!
      if (durable(row)) continue
      owners.set(row.key, turn.id)
      if (anchored) continue
      anchored = true
      anchors.set(row.key, {
        kind: 'turn-fold',
        key: 'fold-' + turn.id,
        turn,
        entryId:
          row.kind === 'message'
            ? row.message.id
            : row.kind === 'activity-group'
              ? (row.localAnchor === undefined ? row.items[0]?.activity.id : row.localAnchor ?? undefined)
              : undefined,
      })
    }
  }
  return { owners, anchors }
}

export function visibleTranscript(
  rows: TranscriptRow[],
  folds: ReturnType<typeof turnFolds>,
  open: ReadonlySet<string>,
): DisplayRow[] {
  const result: DisplayRow[] = []
  for (const row of rows) {
    const fold = folds.anchors.get(row.key)
    if (fold) result.push(fold)
    const owner = folds.owners.get(row.key)
    if (!owner || open.has(owner)) result.push(row)
  }
  return result
}

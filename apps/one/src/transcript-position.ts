import type { AgentSession } from '@waku/client'
import type { PresentedRow } from './transcript-tail'

export type TranscriptPosition =
  { kind: 'tail' } | { kind: 'row'; key: string; viewOffset: number; revision?: number; entryId?: string; tailWhileBusy?: boolean }

export function resumeAtLiveTail(position: TranscriptPosition | undefined, status?: AgentSession['status']) {
  return position?.kind === 'row' && position.tailWhileBusy === true &&
    (status === 'working' || status === 'connecting' || status === 'waiting' || status === 'background')
}

export function firstLiveTurnRow(rows: readonly PresentedRow[], turnId?: string) {
  if (!turnId) return -1
  return rows.findIndex(row => {
    switch (row.kind) {
      case 'message': return row.message.turn_id === turnId
      case 'turn-fold': return row.turn.id === turnId
      case 'activity-group':
      case 'reasoning': return row.turnId === turnId
      case 'working': return false
    }
  })
}

// The live turn extends to the end. A measured row in overscan alone
// doesn't mean the reader could see it when they left the task.
export function watchesLiveTurn(
  start: number, first: number, startY: number | undefined, scrollY: number, height: number,
) {
  return start >= 0 && height > 0 &&
    (first >= start || (startY !== undefined && startY < scrollY + height))
}

// VirtualList reports the mounted range, including overscan. Resolve the
// viewport edge only within that range, even after a jump across a long task.
export function transcriptViewportTop(
  keys: readonly string[],
  frames: ReadonlyMap<string, { y: number; height: number }>,
  range: { first: number; end: number },
  y: number,
  previous?: number,
): number | undefined {
  const first = Math.max(0, range.first)
  const end = Math.min(keys.length, range.end)
  function covers(index: number) {
    const frame = frames.get(keys[index]!)
    // The load-earlier header may occupy the top of the viewport.
    return frame && frame.height > 0 && (index === 0 || frame.y <= y) && y < frame.y + frame.height
  }
  if (previous !== undefined && previous >= first && previous < end && covers(previous))
    return previous
  for (let index = first; index < end; index++) {
    if (covers(index)) return index
  }
  // Range, frame and scroll callbacks can arrive in any order. Don't
  // overwrite a good anchor with a speculative row in the meantime.
  return undefined
}

export function capturePosition(
  keys: readonly string[],
  first: number,
  frameY: number | undefined,
  scrollY: number,
  followingEnd: boolean,
  revision?: number,
): TranscriptPosition | null {
  if (followingEnd) return { kind: 'tail' }
  const key = keys[first]
  if (!key || frameY === undefined || !Number.isFinite(frameY) || !Number.isFinite(scrollY))
    return null
  return { kind: 'row', key, viewOffset: frameY - scrollY, revision }
}

export function positionIndex(
  keys: readonly string[],
  position: TranscriptPosition | undefined,
  revision?: number,
): number | undefined {
  if (!position || position.kind === 'tail') return undefined
  // Message and fold keys contain stable IDs. Block keys can contain positional
  // indexes, so they are only safe to restore against the same revision.
  if (position.revision !== revision && !position.key.startsWith('message-') &&
      !position.key.startsWith('fold-')) return undefined
  const index = keys.indexOf(position.key)
  return index < 0 ? undefined : index
}

export function transcriptPositionEntryId(position: TranscriptPosition | undefined) {
  if (position?.kind !== 'row') return
  return position.entryId || (position.key.startsWith('message-') ? position.key.slice('message-'.length) : undefined)
}

// An entry ID survives a transcript revision and can address an older window.
export function missingTranscriptEntry(
  position: TranscriptPosition | undefined,
  window: {
    hasMoreBefore: boolean
    entries: readonly { data: { kind: string; message?: { id: string }; activity?: { id: string } } }[]
  },
) {
  if (!window.hasMoreBefore) return
  const id = transcriptPositionEntryId(position)
  if (!id || window.entries.some(({ data }) => (data.message?.id ?? data.activity?.id) === id))
    return
  return id
}

export const transcriptFollowEnd = { threshold: 0.5 }

export function showTranscriptBottom(
  viewport: { height: number; content: number; offset: number; tail: boolean },
  historical: boolean,
) {
  // The end of a search or restored window may still be far from the live tail.
  if (historical) return true
  if (viewport.tail || viewport.height <= 0) return false
  return viewport.content - viewport.height - Math.max(0, viewport.offset) > transcriptFollowEnd.threshold
}

export type TranscriptPosition =
  { kind: 'tail' } | { kind: 'row'; key: string; viewOffset: number; revision?: number; entryId?: string; tailWhileBusy?: boolean }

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

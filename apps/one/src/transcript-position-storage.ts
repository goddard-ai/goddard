import type { TranscriptPosition } from './transcript-position'

type StorageAccess = Pick<Storage, 'getItem' | 'setItem'>
const key = (scope: string) => 'goddard.one.transcript-positions.v1:' + encodeURIComponent(scope)
const limit = 8
const object = (value: unknown): value is Record<string, unknown> =>
  !!value && typeof value === 'object' && !Array.isArray(value)

export function rememberTranscriptPosition(
  positions: Map<string, TranscriptPosition>, taskId: string, position: TranscriptPosition,
) {
  positions.delete(taskId)
  positions.set(taskId, position)
  if (positions.size > limit) positions.delete(positions.keys().next().value!)
}

export function readTranscriptPositions(storage: StorageAccess, scope: string, legacy?: () => unknown) {
  const positions = new Map<string, TranscriptPosition>()
  const raw = storage.getItem(key(scope))
  if (raw !== null) {
    const saved: unknown = JSON.parse(raw)
    if (!Array.isArray(saved)) return positions
    for (const item of saved.slice(-limit)) {
      if (!Array.isArray(item) || typeof item[0] !== 'string' || !object(item[1])) continue
      const [taskId, anchor] = item
      if (anchor.kind === 'row' && typeof anchor.entryId === 'string' && anchor.entryId &&
          typeof anchor.viewOffset === 'number' && Number.isFinite(anchor.viewOffset)) {
        rememberTranscriptPosition(positions, taskId, {
          kind: 'row', key: '', entryId: anchor.entryId, viewOffset: anchor.viewOffset,
          tailWhileBusy: anchor.tailWhileBusy === true,
        })
      }
    }
    return positions
  }
  const state = legacy?.()
  if (!object(state) || state.app_state_version !== 1 || !object(state.transcript_scroll_positions))
    return positions
  const anchors = state.transcript_scroll_positions
  const selected = typeof state.selected_session === 'string' ? state.selected_session : null
  const ordered = Object.entries(anchors).filter(([id]) => id !== selected)
  if (selected) ordered.push([selected, anchors[selected]])
  for (const [taskId, anchor] of ordered) {
    if (!object(anchor) || typeof anchor.entry_id !== 'string' || !anchor.entry_id ||
        typeof anchor.offset_in_item !== 'number' || !Number.isFinite(anchor.offset_in_item)) continue
    rememberTranscriptPosition(positions, taskId, {
      kind: 'row', key: '', entryId: anchor.entry_id, viewOffset: -anchor.offset_in_item,
      tailWhileBusy: anchor.tail_while_busy === true,
    })
  }
  return positions
}

export function writeTranscriptPositions(
  storage: StorageAccess, scope: string, positions: ReadonlyMap<string, TranscriptPosition>,
  eligible: (taskId: string) => boolean,
) {
  const saved = JSON.stringify([...positions].filter(([taskId, position]) =>
    position.kind === 'row' && position.entryId && eligible(taskId),
  ))
  if (storage.getItem(key(scope)) !== saved) storage.setItem(key(scope), saved)
}

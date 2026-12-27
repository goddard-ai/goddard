import { expect, test } from 'bun:test'
import { readTranscriptPositions, rememberTranscriptPosition, writeTranscriptPositions } from './transcript-position-storage'

function fixture() {
  const values = new Map<string, string>()
  return {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => { values.set(key, value) },
  }
}

test('imports stable Rust entry anchors and prioritizes the selected task over other positions', () => {
  const legacy = () => ({
    app_state_version: 1,
    selected_session: 'selected',
    transcript_scroll_positions: {
      selected: { entry_id: 'opening-message', offset_in_item: 32, tail_while_busy: true },
      indexOnly: { item_ix: 42, offset_in_item: 2 },
      ...Object.fromEntries(Array.from({ length: 10 }, (_, i) => [
        `task-${i}`, { entry_id: `entry-${i}`, offset_in_item: 6 },
      ])),
    },
  })
  const positions = readTranscriptPositions(fixture(), 'preview', legacy)
  expect(positions.size).toBe(8)
  expect(positions.get('selected')).toEqual({
    kind: 'row', key: '', entryId: 'opening-message', viewOffset: -32, tailWhileBusy: true,
  })
  expect(positions.has('indexOnly')).toBe(false)
})

test('persists durable anchors only in the active preview scope', () => {
  const storage = fixture()
  const positions = new Map()
  rememberTranscriptPosition(positions, 'saved', {
    kind: 'row', key: 'block-7', revision: 99, entryId: 'activity', viewOffset: -5,
  })
  rememberTranscriptPosition(positions, 'private', {
    kind: 'row', key: 'message-private', entryId: 'private', viewOffset: -5,
  })
  rememberTranscriptPosition(positions, 'tail', { kind: 'tail' })
  writeTranscriptPositions(storage, 'preview', positions, (id) => id !== 'private')
  expect([...readTranscriptPositions(storage, 'preview')]).toEqual([['saved', {
    kind: 'row', key: '', entryId: 'activity', viewOffset: -5, tailWhileBusy: false,
  }]])
  expect(readTranscriptPositions(storage, 'other').size).toBe(0)
})

test('a live turn anchor retains the fallback entry and offset across a restart', () => {
  const storage = fixture()
  const positions = new Map()
  const anchor = { kind: 'row', key: '', entryId: 'previous', viewOffset: -18, tailWhileBusy: true } as const
  rememberTranscriptPosition(positions, 'task', anchor)
  writeTranscriptPositions(storage, 'remote', positions, () => true)
  expect(readTranscriptPositions(storage, 'remote').get('task')).toEqual(anchor)
  rememberTranscriptPosition(positions, 'task', { kind: 'tail' })
  writeTranscriptPositions(storage, 'remote', positions, () => true)
  expect(readTranscriptPositions(storage, 'remote').size).toBe(0)
})

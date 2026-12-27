import { expect, test } from 'bun:test'
import { capturePosition, missingTranscriptEntry, positionIndex, showTranscriptBottom } from './transcript-position'

test('restores a row by identity after rows are prepended', () => {
  const position = capturePosition(['a', 'b'], 1, 210, 235, false, 4)
  expect(position).toEqual({ kind: 'row', key: 'b', viewOffset: -25, revision: 4 })
  expect(positionIndex(['older', 'a', 'b'], position!, 4)).toBe(2)
  expect(positionIndex(['older', 'a', 'b'], position!, 5)).toBeUndefined()
  expect(positionIndex(['older'], position!, 4)).toBeUndefined()
  const message = { kind: 'row', key: 'message-id', viewOffset: -25, revision: 4 } as const
  expect(positionIndex(['older', 'message-id'], message, 5)).toBe(1)
  expect(positionIndex(['older'], message, 5)).toBeUndefined()
})

test('records tail following and ignores unmeasured rows', () => {
  expect(capturePosition(['a'], 0, undefined, 10, true)).toEqual({ kind: 'tail' })
  expect(capturePosition(['a'], 0, undefined, 10, false)).toBeNull()
})

test('only request another window for a stable message missing from a partial transcript', () => {
  const position = { kind: 'row' as const, key: 'message-old-id', viewOffset: -20 }
  const window = {
    hasMoreBefore: true,
    entries: [{ data: { kind: 'message', message: { id: 'recent' } } }],
  }
  expect(missingTranscriptEntry(position, window)).toBe('old-id')
  expect(missingTranscriptEntry({ ...position, key: 'message-recent' }, window)).toBeUndefined()
  expect(missingTranscriptEntry({ ...position, key: 'block-12' }, window)).toBeUndefined()
  expect(missingTranscriptEntry(position, { ...window, hasMoreBefore: false })).toBeUndefined()
  expect(missingTranscriptEntry({ kind: 'tail' }, window)).toBeUndefined()
})

test('activity anchors use stable entry IDs across windows', () => {
  const position = { kind: 'row', key: 'block-12', entryId: 'old-activity', viewOffset: -20 } as const
  expect(missingTranscriptEntry(position, { hasMoreBefore: true, entries: [] })).toBe('old-activity')
  expect(missingTranscriptEntry(position, {
    hasMoreBefore: true,
    entries: [{ data: { kind: 'activity', activity: { id: 'old-activity' } } }],
  })).toBeUndefined()
})

test('a work divider follows its stable turn across transcript revisions', () => {
  const position = { kind: 'row', key: 'fold-t', entryId: 'work', revision: 1, viewOffset: -2 } as const
  expect(positionIndex(['message-prompt', 'fold-t', 'message-answer'], position, 2)).toBe(1)
  expect(positionIndex(['message-prompt', 'message-answer'], position, 2)).toBeUndefined()
  expect(missingTranscriptEntry(position, { hasMoreBefore: true, entries: [] })).toBe('work')
})

test('live output growing ahead of a pinned viewport does not flash the bottom button', () => {
  const viewport = { height: 400, content: 800, offset: 400, tail: true }
  expect(showTranscriptBottom(viewport, false)).toBe(false)
  viewport.content += 100
  expect(showTranscriptBottom(viewport, false)).toBe(false)
  viewport.tail = false
  expect(showTranscriptBottom(viewport, false)).toBe(true)
})

test('the bottom button ignores overscroll, unmeasured lists and subpixel gaps', () => {
  const viewport = { height: 400, content: 800, offset: 399.5, tail: false }
  expect(showTranscriptBottom(viewport, false)).toBe(false)
  expect(showTranscriptBottom({ ...viewport, offset: 399 }, false)).toBe(true)
  expect(showTranscriptBottom({ ...viewport, offset: 405 }, false)).toBe(false)
  expect(showTranscriptBottom({ ...viewport, height: 0 }, false)).toBe(false)
  expect(showTranscriptBottom({ ...viewport, content: 400, offset: -20 }, false)).toBe(false)
})

test('a short historical page still offers a route back to the live transcript', () => {
  const viewport = { height: 400, content: 200, offset: 0, tail: true }
  expect(showTranscriptBottom(viewport, true)).toBe(true)
  expect(showTranscriptBottom(viewport, false)).toBe(false)
})

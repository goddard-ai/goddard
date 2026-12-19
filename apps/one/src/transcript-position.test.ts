import { expect, test } from 'bun:test'
import { capturePosition, missingTranscriptMessage, positionIndex } from './transcript-position'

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
  expect(missingTranscriptMessage(position, window)).toBe('old-id')
  expect(missingTranscriptMessage({ ...position, key: 'message-recent' }, window)).toBeUndefined()
  expect(missingTranscriptMessage({ ...position, key: 'block-12' }, window)).toBeUndefined()
  expect(missingTranscriptMessage(position, { ...window, hasMoreBefore: false })).toBeUndefined()
  expect(missingTranscriptMessage({ kind: 'tail' }, window)).toBeUndefined()
})

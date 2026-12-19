import { expect, test } from 'bun:test'
import { createTranscriptFindRefresh, retainedTranscriptMatch } from './transcript-find-refresh'

test('refreshes coalesce and wait for the in-flight scan, then stop cleanly', async () => {
  let callback: (() => void) | undefined
  let resolve: (() => void) | undefined
  let calls = 0
  const timers = {
    set: ((fn: () => void) => {
      callback = fn
      return 1
    }) as unknown as typeof setTimeout,
    clear: (() => {
      callback = undefined
    }) as typeof clearTimeout,
  }
  const coordinator = createTranscriptFindRefresh(
    () => {
      calls++
      return new Promise<void>((done) => {
        resolve = done
      })
    },
    1000,
    timers,
  )
  coordinator.schedule()
  coordinator.schedule()
  callback?.()
  expect(calls).toBe(1)
  coordinator.schedule()
  coordinator.schedule()
  resolve?.()
  await Promise.resolve()
  callback?.()
  expect(calls).toBe(2)
  coordinator.schedule()
  coordinator.stop()
  resolve?.()
  await Promise.resolve()
  expect(calls).toBe(2)
})

test('retains a selected occurrence when new matches appear earlier', () => {
  const a = { entryId: 'a', field: 'content', offset: 1 }
  const b = { entryId: 'b', field: 'output', offset: 8 }
  expect(retainedTranscriptMatch([a, b], 1, [a, a, b])).toBe(2)
  expect(
    retainedTranscriptMatch([{ entryId: 'a' }, { entryId: 'a' }], 1, [
      { entryId: 'x' },
      { entryId: 'a' },
      { entryId: 'a' },
    ]),
  ).toBe(2)
  expect(retainedTranscriptMatch([a, b], 1, [a])).toBe(0)
  expect(retainedTranscriptMatch([a], 0, [])).toBe(0)
})

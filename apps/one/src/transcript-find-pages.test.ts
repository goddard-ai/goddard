import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { findRetainedTranscript } from './transcript-find-pages'

function pages(total: number, change?: (page: number) => object) {
  let page = 0
  return {
    request: async ({
      request,
    }: {
      request: { cursor?: { fieldOffset: number }; knownRevision?: number }
    }) => {
      const start = page++ * 200
      expect(request.cursor?.fieldOffset ?? 0).toBe(start)
      expect(request.knownRevision).toBe(start ? 17 : undefined)
      const count = Math.min(200, total - start)
      return {
        type: 'transcriptFind',
        result: {
          sessionId: 'task',
          revision: 17,
          indexComplete: true,
          matches: Array.from({ length: count }, (_, index) => ({
            entryId: 'message',
            field: 'content',
            offset: start + index,
            seq: 1,
            len: 1,
            snippet: 'text',
          })),
          count,
          complete: count < 200,
          cursor: { seq: 1, fieldOffset: start + count },
          ...change?.(page),
        },
      }
    },
  } as unknown as WakuClient
}

test('retained scans pass 500, keep progress immutable and distinguish an exact limit from overflow', async () => {
  for (const total of [601, 20_000, 20_001]) {
    const progress: { offset?: number }[][] = []
    const result = await findRetainedTranscript(
      pages(total),
      'task',
      'x',
      () => true,
      (page) => progress.push(page),
    )
    expect(progress[0]).toHaveLength(200)
    expect(progress.length).toBeLessThan(10)
    expect(result?.matches).toHaveLength(Math.min(total, 20_000))
    expect(result?.matches.at(-1)?.offset).toBe(Math.min(total, 20_000) - 1)
    expect(result?.matches[0]).not.toHaveProperty('snippet')
    expect(result?.complete).toBe(total <= 20_000)
  }
})

test('retained scans discard cancelled replies, stale revisions and cycling continuations', async () => {
  let active = true
  const cancelled = pages(1000, () => {
    active = false
    return {}
  })
  expect(await findRetainedTranscript(cancelled, 'task', 'x', () => active)).toBeNull()
  const changed = pages(601, (page) => ({ revision: page === 3 ? 18 : 17 }))
  await expect(findRetainedTranscript(changed, 'task', 'x', () => true)).rejects.toThrow('changed')
  const cycle = pages(801, (page) => (page === 3 ? { cursor: { seq: 1, fieldOffset: 200 } } : {}))
  await expect(findRetainedTranscript(cycle, 'task', 'x', () => true)).rejects.toThrow('continue')
})

test('an unconverted transcript cannot be reported as no matches', async () => {
  const pending = pages(0, () => ({ complete: false, cursor: null, indexComplete: false }))
  await expect(findRetainedTranscript(pending, 'task', 'x', () => true)).rejects.toThrow(
    'incomplete',
  )
})

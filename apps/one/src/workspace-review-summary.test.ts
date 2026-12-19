import { expect, test } from 'bun:test'
import { reviewSourceLabel, reviewTotals } from './workspace-review-summary'

test('review totals count Git numstat columns, ignoring binary markers and malformed lines', () => {
  expect(reviewTotals('2\t4\tfile name.ts\n-\t-\timage.png\n3\t0\ta\tb\n1\t2\ninvalid')).toEqual({
    additions: 5,
    deletions: 4,
  })
  expect(reviewTotals('')).toEqual({ additions: 0, deletions: 0 })
})
test('Last Turn means the exact checkpoint, not the same numbered turn in another task', () => {
  const source = { lastTurn: { session_id: 'task', turn_id: 'a', turn_count: 4 } }
  expect(reviewSourceLabel(source, { lastTurn: { ...source.lastTurn } })).toBe('Last Turn')
  for (const change of [{ session_id: 'other' }, { turn_id: 'b' }, { turn_count: 5 }]) {
    expect(reviewSourceLabel(source, { lastTurn: { ...source.lastTurn, ...change } })).toBe(
      'Turn 4',
    )
  }
  expect(reviewSourceLabel(source, null)).toBe('Turn 4')
  expect(reviewSourceLabel('staged', source)).toBe('Staged')
})

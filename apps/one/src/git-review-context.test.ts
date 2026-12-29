import { expect, test } from 'bun:test'
import type { DiffLine } from './diff-presentation'
import {
  gapAction,
  reopenContext,
  collapseReviewContext,
  expandReviewGap,
  type ReviewGap,
} from './git-review-context'

function fixture(count: number, changes: number[]): DiffLine[] {
  const lines: DiffLine[] = [
    { kind: 'hunk', text: `@@ -1,${count} +1,${count} @@`, oldLine: null, newLine: null },
  ]
  for (let number = 1; number <= count; number++) {
    if (changes.includes(number)) {
      lines.push({ kind: 'remove', text: `old ${number}`, oldLine: number, newLine: null })
      lines.push({ kind: 'add', text: `new ${number}`, oldLine: null, newLine: number })
    } else lines.push({ kind: 'context', text: `line ${number}`, oldLine: number, newLine: number })
  }
  return lines
}

test('collapses leading, between and trailing context with desktop boundaries', async () => {
  const lines = fixture(30, [8, 17])
  const rows = await collapseReviewContext(lines, true, () => true)
  const gaps = rows!.filter((row): row is ReviewGap => row.kind === 'gap')
  expect(gaps.map((gap) => [gap.position, gap.end - gap.start])).toEqual([
    ['leading', 4],
    ['between', 2],
    ['trailing', 10],
  ])
  const expanded = expandReviewGap(rows!, lines, gaps[1]!.key, 'all')
  expect(
    expanded.filter((row) => row.kind === 'line' && ['line 12', 'line 13'].includes(row.line.text)),
  ).toHaveLength(2)
  expect(expanded.filter((row) => row.kind === 'gap')).toHaveLength(2)
})

test('expands 100 lines from the requested gap edge without losing context', async () => {
  const lines = fixture(230, [221])
  let rows = (await collapseReviewContext(lines, true, () => true))!
  const gap = rows.find((row): row is ReviewGap => row.kind === 'gap')!
  expect(gap.end - gap.start).toBe(217)
  rows = expandReviewGap(rows, lines, gap.key, 'end')
  const remaining = rows.find((row): row is ReviewGap => row.kind === 'gap')!
  expect(remaining.end - remaining.start).toBe(117)
  expect(rows.find((row) => row.kind === 'line' && row.line.newLine === 118)).toBeDefined()
  rows = expandReviewGap(rows, lines, gap.key, 'all')
  const trailing = rows.find((row): row is ReviewGap => row.kind === 'gap')!
  expect(trailing.position).toBe('trailing')
  rows = expandReviewGap(rows, lines, trailing.key, 'all')
  expect(rows.filter((row) => row.kind === 'gap')).toHaveLength(0)
  expect(rows.filter((row) => row.kind === 'line')).toHaveLength(231)
})

test('marks context omitted by the daemon as unavailable rather than expandable', async () => {
  const lines: DiffLine[] = [
    { kind: 'hunk', text: '@@ -5 +5 @@', oldLine: null, newLine: null },
    { kind: 'remove', text: 'old', oldLine: 5, newLine: null },
    { kind: 'add', text: 'new', oldLine: null, newLine: 5 },
    { kind: 'hunk', text: '@@ -20 +20 @@', oldLine: null, newLine: null },
    { kind: 'context', text: 'later', oldLine: 20, newLine: 20 },
  ]
  const rows = (await collapseReviewContext(lines, false, () => true))!
  const gaps = rows.filter((row): row is ReviewGap => row.kind === 'gap')
  expect(gaps.map((gap) => gap.missing)).toEqual([4, 14])
  expect(expandReviewGap(rows, lines, gaps[0]!.key, 'all')).toEqual(rows)
  expect(await collapseReviewContext(lines, true, () => false)).toBeNull()
})

test('the gap label reveals 100 lines per edge and Shift requests all remaining rows', async () => {
  const lines = fixture(520, [2, 519])
  const rows = (await collapseReviewContext(lines, true, () => true))!
  const gap = rows.find((row): row is ReviewGap => row.kind === 'gap')!
  const expanded = expandReviewGap(rows, lines, gap.key, gapAction('both', false))
  expect(expanded.find((row) => row.kind === 'gap')).toEqual({
    ...gap,
    start: gap.start + 100,
    end: gap.end - 100,
  })
  for (const direction of ['start', 'end', 'both'] as const) {
    const all = expandReviewGap(expanded, lines, gap.key, gapAction(direction, true))
    expect(all.some((row) => row.kind === 'gap')).toBe(false)
    expect(all.flatMap((row) => (row.kind === 'line' ? [row.line] : []))).toEqual(lines.slice(1))
  }
})

test('restored context fits its row budget and covers the original gap exactly once', async () => {
  const lines = fixture(20, [18])
  const rows = (await collapseReviewContext(lines, true, () => true))!
  const gap = rows[0] as ReviewGap
  for (let capacity = 1; capacity <= gap.end - gap.start; capacity++) {
    for (let target = gap.start; target < gap.end; target++) {
      const restored = reopenContext(rows, lines, 0, target, capacity)
      if (!restored) {
        expect(capacity).toBeLessThan(3)
        continue
      }
      expect(restored.length).toBeLessThanOrEqual(rows.length - 1 + capacity)
      expect(restored.some((row) => row.kind === 'line' && row.key === 'line:' + target)).toBe(true)
      expect(new Set(restored.map((row) => row.key)).size).toBe(restored.length)
      let all = restored
      for (const row of restored)
        if (row.kind === 'gap') all = expandReviewGap(all, lines, row.key, 'all')
      expect(all).toEqual(expandReviewGap(rows, lines, gap.key, 'all'))
    }
  }
})

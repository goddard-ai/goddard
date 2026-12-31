import { expect, test } from 'bun:test'
import { initialReviewPage, restoreReviewContext, anchorFileIndex, anchorRowIndex, pageStartAnchor, reviewAnchor, reviewLanding } from './review-scroll'
import {
  expandDiffFile,
  diffFilePage,
  diffStack,
  prepareDiffFiles,
  preparePagedDiffFile,
  REVIEW_LINE_LIMIT,
} from './git-diff-stack'
import { createReviewNavigation } from './review-navigation'

test('a remembered review line follows a moved file and falls back when its content changes', async () => {
  const patch = '@@ -1,2 +1,2 @@\n same\n-old\n+new\n'
  const files = (await prepareDiffFiles(
    [
      { label: 'other', patch: '' },
      { label: 'a.ts', patch },
    ],
    true,
    () => true,
  ))!
  const anchor = {
    label: 'a.ts',
    index: 0,
    line: { kind: 'add' as const, text: 'new', oldLine: null, newLine: 2 },
    lineIndex: 3,
  }
  expect(anchorFileIndex(files, anchor)).toBe(1)
  expect(anchorRowIndex(files[1]!, anchor)).not.toBeNull()
  expect(
    anchorRowIndex(files[1]!, { ...anchor, line: { ...anchor.line, text: 'changed' } }),
  ).toBeNull()
  expect(anchorFileIndex([files[1]!, files[1]!], { ...anchor, index: 9 })).toBe(-1)
})

test('scroll anchors are scoped by review source and can be cleared by explicit navigation', () => {
  const nav = createReviewNavigation()
  const anchor = { label: 'a.ts', index: 0, line: null }
  nav.rememberAnchor('staged', anchor)
  expect(nav.anchor('staged')).toEqual(anchor)
  expect(nav.anchor('unstaged')).toBeNull()
  nav.rememberAnchor('staged', null)
  expect(nav.anchor('staged')).toBeNull()
})

test('a saved line resolves inside its large diff page', async () => {
  const patch = '@@ -0,0 +1,50001 @@\n' + '+line\n'.repeat(REVIEW_LINE_LIMIT + 1)
  const prepared = (await preparePagedDiffFile({ label: 'big', patch }, true, () => true))!
  const index = REVIEW_LINE_LIMIT
  const line = prepared.file.lines[index]!
  const anchor = { label: 'big', index: 0, lineIndex: index, line }
  const row = anchorRowIndex(prepared.file, anchor)!
  const page = Math.floor(row / (REVIEW_LINE_LIMIT - 1))
  expect(page).toBe(1)
  expect(anchorRowIndex(diffFilePage(prepared, page), anchor)).toBe(row % (REVIEW_LINE_LIMIT - 1))
  expect(anchorRowIndex(diffFilePage(prepared, 0), anchor)).toBeNull()
  const files = [diffFilePage(prepared, page)]
  const stack = diffStack(files)
  const header = reviewAnchor(files[0]!, stack.items[0]!, -8, 0, REVIEW_LINE_LIMIT - 1)
  expect(anchorRowIndex(prepared.file, header)).toBe(REVIEW_LINE_LIMIT - 1)
  expect(reviewLanding(files, stack.headers, 0, header, 0, REVIEW_LINE_LIMIT - 1))
    .toEqual({ index: 0, viewOffset: -8 })
  const moved = [{ label: 'added', patch: '' }, prepared.file]
  const restored = initialReviewPage(moved, 1, prepared.file, header)
  expect(restored.page).toBe(1)
  expect(reviewLanding(files, stack.headers, 0, restored.anchor, 1, REVIEW_LINE_LIMIT - 1))
    .toEqual({ index: 0, viewOffset: -8 })
  expect(initialReviewPage(moved, 1, prepared.file, null)).toEqual({ page: 0, anchor: null })
  expect(initialReviewPage([...moved, prepared.file], 1, prepared.file, header))
    .toEqual({ page: 0, anchor: null })
  const pageStart = pageStartAnchor(prepared.file, 0, page, REVIEW_LINE_LIMIT - 1)!
  expect(anchorRowIndex(prepared.file, pageStart)).toBe(REVIEW_LINE_LIMIT - 1)
})

test('an explicit page change remembers unparsed text without scrolling', async () => {
  const patch = Array.from({ length: REVIEW_LINE_LIMIT + 1 }, (_, i) => `raw ${i}`).join('\n')
  const prepared = (await preparePagedDiffFile({ label: 'raw', patch }, true, () => true))!
  const anchor = pageStartAnchor(prepared.file, 3, 1, REVIEW_LINE_LIMIT - 1)!
  expect(anchor).toEqual({
    label: 'raw',
    index: 3,
    line: null,
    raw: { index: REVIEW_LINE_LIMIT - 1, text: `raw ${REVIEW_LINE_LIMIT - 1}` },
  })
  const moved = initialReviewPage([prepared.file], 0, prepared.file, anchor)
  expect(moved).toEqual({ page: 1, anchor: { ...anchor, index: 0 } })
  const changed = { ...anchor, raw: { ...anchor.raw!, text: 'different' } }
  expect(initialReviewPage([prepared.file], 0, prepared.file, changed).page).toBe(0)
  expect(pageStartAnchor(prepared.file, 3, 2, REVIEW_LINE_LIMIT - 1)).toBeNull()
})

test('review restores the measured offset only for a surviving line or header', async () => {
  const patch = '@@ -1,2 +1,2 @@\n same\n-old\n+new\n'
  const files = (await prepareDiffFiles(
    [{ label: 'a', patch }, { label: 'b', patch }], true, () => true,
  ))!
  const stack = diffStack(files)
  const anchor = reviewAnchor(files[0]!, stack.items[3]!, -7.5)
  expect(anchor.line?.text).toBe('new')
  const reordered = [files[1]!, files[0]!]
  const { headers } = diffStack(reordered)
  expect(reviewLanding(reordered, headers, 0, anchor)).toEqual({ index: headers[1]! + 3, viewOffset: -7.5 })
  const changed = { ...anchor, line: { ...anchor.line!, text: 'other' } }
  expect(reviewLanding(reordered, headers, 0, changed)).toEqual({ index: headers[1], viewOffset: 0 })
  const header = reviewAnchor(files[0]!, stack.items[0]!, -6)
  expect(reviewLanding(reordered, headers, 0, header)).toEqual({ index: headers[1], viewOffset: -6 })
})

test('raw review offsets are scoped to their original file, page and text', async () => {
  const files = (await prepareDiffFiles(
    [{ label: 'raw', patch: 'first\nsecond' }],
    true,
    () => true,
  ))!
  const stack = diffStack(files)
  const anchor = reviewAnchor(files[0]!, stack.items[2]!, -13.25, 7, 500)
  const header = reviewAnchor(files[0]!, stack.items[0]!, -2, 7, 500)
  expect(header.raw).toEqual({ index: 500, text: 'first' })
  expect(reviewLanding(files, stack.headers, 0, header, 7, 500)).toEqual({
    index: 0,
    viewOffset: -2,
  })
  expect(reviewLanding(files, stack.headers, 0, header, 7, 0)).toEqual({ index: 0, viewOffset: 0 })
  expect(anchor.raw).toEqual({ index: 501, text: 'second' })
  expect(reviewLanding(files, stack.headers, 0, anchor, 7, 500)).toEqual({
    index: 2,
    viewOffset: -13.25,
  })
  for (const [index, page] of [
    [6, 500],
    [7, 0],
    [7, 501],
  ] as const)
    expect(reviewLanding(files, stack.headers, 0, anchor, index, page)).toEqual({
      index: 0,
      viewOffset: 0,
    })
})

test('reopening a review reveals the actual expanded line, following its file and measured offset', async () => {
  const patch = '@@ -1,601 +1,601 @@\n' + ' same\n'.repeat(600) + '-old\n+new\n'
  const files = (await prepareDiffFiles(
    [
      { label: 'first', patch },
      { label: 'other', patch: '' },
    ],
    true,
    () => true,
  ))!
  const original = diffStack(files)
  const expanded = expandDiffFile(files, 0, files[0]!.rows[0]!.key, 'all')
  const anchor = reviewAnchor(expanded[0]!, diffStack(expanded).items[300]!, -4.5)
  const restored = restoreReviewContext([files[1]!, files[0]!], anchor)
  const stack = diffStack(restored)
  const landing = reviewLanding(restored, stack.headers, 0, anchor)
  expect(landing.viewOffset).toBe(-4.5)
  expect(stack.items[landing.index!]).toMatchObject({
    index: 1,
    row: { kind: 'line', key: 'line:300' },
  })
  expect(stack.items.length).toBeLessThanOrEqual(original.items.length + 199)
  expect(files[0]!.rows[0]!.kind).toBe('gap')
  const gaps = restored[1]!.rows.filter((row) => row.kind === 'gap')
  expect(gaps.map((gap) => gap.position)).toEqual(['leading', 'between'])
  let reopened = restored
  for (const gap of gaps) reopened = expandDiffFile(reopened, 1, gap.key, 'all')
  expect(reopened[1]!.rows).toEqual(expanded[0]!.rows)
})

test('restoration ignores gap markers, stale text, other pages and exhausted stacks', async () => {
  const patch = '@@ -1,31 +1,31 @@\n' + ' same\n'.repeat(30) + '-old\n+new\n'
  const files = (await prepareDiffFiles([{ label: 'a', patch }], true, () => true))!
  const file = files[0]!
  const marker = reviewAnchor(file, diffStack(files).items[1]!, -2)
  expect(restoreReviewContext(files, marker)).toBe(files)
  const expanded = expandDiffFile(files, 0, file.rows[0]!.key, 'all')
  const anchor = reviewAnchor(expanded[0]!, diffStack(expanded).items[10]!, -4, 3)
  expect(restoreReviewContext(files, anchor, 2)).toBe(files)
  expect(restoreReviewContext(files, anchor, 3)[0]!.rows).toEqual(expanded[0]!.rows)
  expect(
    restoreReviewContext(files, { ...anchor, line: { ...anchor.line!, text: 'changed' } }, 3),
  ).toBe(files)
  const full = [
    file,
    {
      ...file,
      label: 'other',
      rows: [],
      rawLines: Array<string>(REVIEW_LINE_LIMIT - file.rows.length - 2).fill('raw'),
    },
  ]
  expect(restoreReviewContext(full, { ...anchor, index: 0 })).toBe(full)
})

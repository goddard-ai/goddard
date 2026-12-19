import { expect, test } from 'bun:test'
import { anchorFileIndex, anchorRowIndex } from './review-scroll'
import {
  diffFilePage,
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
})

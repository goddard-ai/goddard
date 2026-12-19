import { expect, test } from 'bun:test'
import {
  reconcileReviewDirectories,
  reviewDirectories,
  reviewCursorIndex,
  reviewTreeRows,
  selectReviewFile,
} from './review-tree'

const files = [
  'README.md',
  'src/app/main.ts',
  'src/app/view.ts',
  'src/root.ts',
  'tests/test.ts',
].map((label) => ({ label, patch: label }))

test('lands on the requested file and falls back when it no longer exists', () => {
  expect(selectReviewFile(files, 'src/app/view.ts')).toBe('src/app/view.ts')
  expect(selectReviewFile(files, 'missing.ts')).toBe('README.md')
  expect(selectReviewFile([], 'missing.ts')).toBeNull()
})

test('groups shared directories and respects collapsed branches', () => {
  const directories = reviewDirectories(files)
  expect([...directories]).toEqual(['src', 'src/app', 'tests'])
  const rows = reviewTreeRows(files, new Set(['src']), '')
  expect(rows.map((row) => row.name)).toEqual(['README.md', 'src', 'app', 'root.ts', 'tests'])
  expect(rows.find((row) => row.name === 'app')).toMatchObject({
    kind: 'directory',
    expanded: false,
    depth: 1,
  })
})

test('filter reveals matching ancestors without changing expansion', () => {
  const expanded = new Set<string>()
  expect(reviewTreeRows(files, expanded, 'MAIN').map((row) => row.name)).toEqual([
    'src',
    'app',
    'main.ts',
  ])
  expect(expanded.size).toBe(0)
})

test('refresh keeps existing collapses and expands new directories', () => {
  expect([
    ...reconcileReviewDirectories(
      new Set(['src', 'src/app', 'old']),
      new Set(['src', 'old']),
      new Set(['src', 'src/app', 'src/new']),
    ),
  ]).toEqual(['src', 'src/new'])
})

test('cursor survives reordered diffs and falls back to the selected file or first visible row', () => {
  const dirs = reviewDirectories(files)
  const rows = reviewTreeRows(files, dirs, '')
  const key = rows.find((row) => row.name === 'view.ts')!.key
  const changed = reviewTreeRows(files.slice(1), dirs, '')
  expect(changed[reviewCursorIndex(changed, key, 0)]?.name).toBe('view.ts')
  const folded = reviewTreeRows(files, new Set(), '')
  expect(reviewCursorIndex(folded, key, 0)).toBe(0)
  expect(reviewCursorIndex(folded, key, 2)).toBe(0)
  expect(reviewCursorIndex([], key, 2)).toBe(-1)
})

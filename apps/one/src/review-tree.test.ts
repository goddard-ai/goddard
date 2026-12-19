import { expect, test } from 'bun:test'
import {
  reconcileReviewDirectories,
  reviewDirectories,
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

import { expect, test } from 'bun:test'
import {
  initialReviewFilter,
  reconcileReviewDirectories,
  reviewDirectories,
  reviewCursorIndex,
  reviewTreeKey,
  reviewRowAlignment,
  reviewTreeScroll,
  reviewSelectionIndex,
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

test('duplicate file sections jump independently and refresh falls back by path', () => {
  const duplicate = [files[0]!, files[1]!, files[0]!]
  const selected = { label: 'README.md', index: 2 }
  expect(reviewSelectionIndex(duplicate, selected)).toBe(2)
  expect(reviewSelectionIndex(duplicate.slice(1), selected)).toBe(1)
  expect(reviewSelectionIndex([files[1]!], selected)).toBe(0)
  expect(reviewSelectionIndex([], selected)).toBe(-1)
})
test('tree navigation keeps the cursor distinct from activation and respects filter expansion', () => {
  const rows = reviewTreeRows(files, reviewDirectories(files), '')
  const key = (index: number, value: string) => reviewTreeKey(rows, index, value)
  expect(key(0, 'ArrowUp')).toBe(0)
  expect(key(1, 'ArrowRight')).toBe(2)
  expect(key(2, 'ArrowLeft')).toBe('activate')
  expect(key(4, 'ArrowLeft')).toBe(2)
  expect(key(4, 'ArrowRight')).toBe('stay')
  expect(key(4, 'Home')).toBe(0)
  expect(key(4, 'End')).toBe(rows.length - 1)
  expect(key(rows.length - 1, 'ArrowDown')).toBe(rows.length - 1)
  expect(key(3, 'Enter')).toBe('activate')
  expect(key(3, ' ')).toBe('activate')
  expect(key(3, 'Tab')).toBeNull()
  expect(reviewTreeKey(reviewTreeRows(files, new Set(), ''), 1, 'ArrowRight')).toBe(
    'activate',
  )
  expect(reviewTreeKey([], 0, 'ArrowDown')).toBeNull()
})

test('moving the tree cursor scrolls only far enough to reveal a clipped row', () => {
  for (const height of [26, 30]) {
    const viewport = { y: height * 2, height: height * 4 }
    expect(reviewRowAlignment(1, height, viewport)).toBe(0)
    expect(reviewRowAlignment(2, height, viewport)).toBeNull()
    expect(reviewRowAlignment(5, height, viewport)).toBeNull()
    expect(reviewRowAlignment(6, height, viewport)).toBe(1)
    expect(reviewRowAlignment(2, height, { ...viewport, y: viewport.y + 1 })).toBe(0)
  }
})

test('restore a scrolled tree once both dimensions arrive and clamp after a divider resize', () => {
  const restore = reviewTreeScroll(348.5)
  expect(restore(0, 700)).toBeNull()
  expect(restore(260, 0)).toBeNull()
  expect(restore(260, 700)).toBe(348.5)
  expect(restore(300, 700)).toBeNull()
  expect(reviewTreeScroll(348.5)(400, 700)).toBe(300)
  expect(reviewTreeScroll(100)(400, 300)).toBe(0)
  expect(reviewTreeScroll(0)(400, 700)).toBeNull()
})

test('review paths use Rust ASCII folding and Unicode scalar order without mixing directories', () => {
  const files = ['ä/b.ts', 'Ä/c.ts', 'Ä/a.ts', '𐀀.ts', '\uE000.ts', 'README', 'readme']
    .map((label) => ({ label, patch: label }))
  const expanded = reviewDirectories(files)
  const rows = reviewTreeRows(files, expanded, '')
  expect(rows.map((row) => row.name)).toEqual([
    'README', 'readme', 'Ä', 'a.ts', 'c.ts', 'ä', 'b.ts', '\uE000.ts', '𐀀.ts',
  ])
  expect(reviewTreeRows(files, expanded, '  Ä/  ').map((row) => row.name))
    .toEqual(['Ä', 'a.ts', 'c.ts'])
  expect(reviewTreeKey(rows, 4, 'ArrowLeft')).toBe(2)
  expect(initialReviewFilter(files, 'ä/b.ts', 'Ä/')).toBe('')
  expect(initialReviewFilter(files, 'Ä/a.ts', '  Ä/A  ')).toBe('  Ä/A  ')
  expect(initialReviewFilter(files, 'missing', 'Ä/')).toBe('Ä/')
})

test('Left on a filtered directory toggles its saved expansion without moving to its parent', () => {
  const rows = reviewTreeRows(files, new Set(), 'MAIN')
  expect(rows[1]).toMatchObject({ name: 'app', expanded: true })
  expect(reviewTreeKey(rows, 1, 'ArrowLeft')).toBe('activate')
})

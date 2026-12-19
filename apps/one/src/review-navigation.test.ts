import { expect, test } from 'bun:test'
import { createReviewNavigation, reviewNavigation } from './review-navigation'
import { initialReviewSelection, reviewSelectionIndex } from './review-tree'

const files = ['a.ts', 'b.ts', 'a.ts'].map((label) => ({ label, patch: '' }))

test('review selections follow their source and preserve duplicate file occurrences', () => {
  const navigation = createReviewNavigation()
  navigation.rememberSource('staged')
  navigation.rememberSelection('staged', { label: 'a.ts', index: 2 })
  navigation.rememberSelection('unstaged', { label: 'b.ts', index: 1 })
  expect(navigation.source()).toBe('staged')
  const saved = initialReviewSelection(files, null, navigation.selection('staged'))
  expect(reviewSelectionIndex(files, saved)).toBe(2)
  expect(reviewSelectionIndex(files.slice(0, 2), saved)).toBe(0)
  expect(navigation.selection('unstaged')?.label).toBe('b.ts')
  // A deliberate file-open action always wins over the remembered file.
  expect(initialReviewSelection(files, 'b.ts', saved).label).toBe('b.ts')
  expect(reviewSelectionIndex(files, initialReviewSelection(files, 'b.ts', saved))).toBe(1)
})

test('review state is isolated by owner, task, checkout and privacy', () => {
  const local = reviewNavigation('local:test', 'task', '/repo', false)
  local.rememberSource('unstaged')
  local.rememberSelection('unstaged', { label: 'private-path.ts', index: 0 })
  expect(reviewNavigation('local:test', 'task', '/repo', false)).toBe(local)
  for (const other of [
    reviewNavigation('remote:test', 'task', '/repo', false),
    reviewNavigation('local:test', 'other', '/repo', false),
    reviewNavigation('local:test', 'task', '/other', false),
    reviewNavigation('local:test', 'task', '/repo', true),
  ]) {
    expect(other.source()).toBe('uncommitted')
    expect(other.selection('unstaged')).toBeNull()
  }
})

test('a saved checkpoint is never silently reopened after the task advances', () => {
  const navigation = createReviewNavigation()
  const turn = { lastTurn: { session_id: 'task', turn_id: 'old', turn_count: 1 } }
  navigation.rememberSource(turn)
  navigation.rememberSelection(turn, { label: 'old.ts', index: 0 })
  expect(navigation.source()).toBe('uncommitted')
  expect(
    navigation.selection({ lastTurn: { ...turn.lastTurn, turn_id: 'new', turn_count: 2 } }),
  ).toBeNull()
})

test('review tree remembers collapsed folders and filter while admitting new directories', async () => {
  const { reconcileReviewDirectories } = await import('./review-tree')
  const navigation = createReviewNavigation()
  const directories = new Set(['src', 'src/ui', 'tests'])
  const expanded = new Set(['src', 'tests'])
  navigation.rememberTree('staged', { directories, expanded })
  navigation.rememberFilter('button')
  directories.add('unrelated')
  expanded.add('src/ui')
  const saved = navigation.tree('staged')!
  expect([...saved.directories]).toEqual(['src', 'src/ui', 'tests'])
  expect([
    ...reconcileReviewDirectories(
      saved.directories,
      saved.expanded,
      new Set(['src', 'src/ui', 'src/new']),
    ),
  ]).toEqual(['src', 'src/new'])
  expect(navigation.tree('unstaged')).toBeNull()
  navigation.clearTree()
  expect(navigation.tree('staged')).toBeNull()
  expect(navigation.filter()).toBe('button')
})

test('review tree and filter state do not cross owner or privacy boundaries', () => {
  const owner = reviewNavigation('tree-owner', 'task', '/repo', false)
  owner.rememberFilter('secret')
  owner.rememberTree('uncommitted', { directories: new Set(['src']), expanded: new Set() })
  for (const other of [
    reviewNavigation('other-owner', 'task', '/repo', false),
    reviewNavigation('tree-owner', 'task', '/repo', true),
  ]) {
    expect(other.filter()).toBe('')
    expect(other.tree('uncommitted')).toBeNull()
  }
})

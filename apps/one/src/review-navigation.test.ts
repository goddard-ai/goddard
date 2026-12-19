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

import { expect, test } from 'bun:test'
import { gitPanelPrimary } from './git-panel-primary'

const file = { path: 'a', status: 'M', additions: 1, deletions: 0, untracked: false }
const clean = { upstream: null, staged: [], unstaged: [], can_push: false }
const dirty = { upstream: null, staged: [file], unstaged: [file], can_push: true }

test('Git panel prioritizes upstream sync, then the index even for a partially staged file', () => {
  const upstream = { name: 'origin/main', behind: 1, ahead: 1 }
  expect(gitPanelPrimary({ ...dirty, upstream })).toBe('sync')
  expect(gitPanelPrimary({ ...dirty, upstream: { ...upstream, behind: 0 } })).toBe('commit')
  expect(gitPanelPrimary({ ...dirty, staged: [] })).toBe('confirm-all')
})

test('Git panel offers push only for a clean pushable checkout', () => {
  expect(gitPanelPrimary({ ...clean, can_push: true })).toBe('push')
  expect(gitPanelPrimary(clean)).toBeNull()
  expect(gitPanelPrimary(null)).toBeNull()
})

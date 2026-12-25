import { expect, test } from 'bun:test'
import { matchesCommitScope } from './git-commit-scope'

test('commit all requires fresh confirmation after untracked additions or staging', () => {
  const file = { path: 'a', status: 'M', additions: 1, deletions: 0, untracked: false }
  const extra = { ...file, path: 'b', status: '??', untracked: true }
  const original = { branch: 'dev', staged: [], unstaged: [file] }
  expect(matchesCommitScope(original, { ...original, unstaged: [file, extra] }, true)).toBe(false)
  expect(matchesCommitScope(original, { ...original, staged: [file] }, true)).toBe(false)
  expect(matchesCommitScope(original, original, true)).toBe(true)
})

test('staged commits tolerate unrelated working changes but reject index and branch changes', () => {
  const file = { path: 'a', status: 'M', additions: 1, deletions: 0, untracked: false }
  const original = { branch: 'dev', staged: [file], unstaged: [] }
  expect(matchesCommitScope(original, { ...original, unstaged: [file] }, false)).toBe(true)
  expect(matchesCommitScope(original, { ...original, branch: 'other' }, false)).toBe(false)
  expect(
    matchesCommitScope(original, { ...original, staged: [{ ...file, additions: 2 }] }, false),
  ).toBe(false)
})

test('including a partially staged file checks both versions independently', () => {
  const file = { path: 'a', status: 'M', additions: 1, deletions: 0, untracked: false }
  const reviewed = { branch: 'dev', staged: [file], unstaged: [{ ...file, additions: 2 }] }
  expect(matchesCommitScope(reviewed, reviewed, true)).toBe(true)
  expect(matchesCommitScope(reviewed, { ...reviewed, staged: reviewed.unstaged }, true)).toBe(false)
  expect(matchesCommitScope(reviewed, { ...reviewed, unstaged: [] }, true)).toBe(false)
})

test('commit requires review again if HEAD moves, including the first commit', () => {
  const file = { path: 'a', status: 'M', additions: 1, deletions: 0, untracked: false }
  const reviewed = { branch: 'dev', head: 'first', staged: [file], unstaged: [] }
  expect(matchesCommitScope(reviewed, { ...reviewed, head: 'second' }, false)).toBe(false)
  expect(matchesCommitScope({ ...reviewed, head: undefined }, reviewed, false)).toBe(false)
  expect(matchesCommitScope(reviewed, reviewed, false)).toBe(true)
})

test('a different staged revision requires review even with identical diff counts', () => {
  const file = { path: 'a', status: 'M', additions: 1, deletions: 1, untracked: false }
  const reviewed = { branch: 'dev', staged: [file], unstaged: [], staged_revision: 'index-one' }
  expect(matchesCommitScope(reviewed, { ...reviewed, staged_revision: 'index-two' }, false)).toBe(false)
  expect(matchesCommitScope(reviewed, { ...reviewed, staged_revision: undefined }, false)).toBe(false)
  expect(matchesCommitScope(reviewed, reviewed, false)).toBe(true)
})

import { expect, test } from 'bun:test'
import { remoteCheckoutCurrent, remoteGitTarget } from './remote-git'

const projects = [
  { id: 'other', path: '/other' },
  { id: 'p', path: '/repo' },
]
const task = { project_id: 'p' }
const worktree = { kind: 'worktree' as const, path: '/linked', baseBranch: 'dev' }

test('identical remote checkouts on separate hosts have independent Git journals', () => {
  const first = remoteGitTarget('east', task, projects)
  const second = remoteGitTarget('west', task, projects)
  expect(first).toMatchObject({ cwd: '/repo', base: null })
  expect(second?.daemon).not.toBe(first?.daemon)
  expect(first?.daemon).not.toBe('local')
})

test('remote worktree review uses the linked path and its own base', () => {
  expect(remoteGitTarget('east', { ...task, workspace: worktree }, projects)).toMatchObject({
    cwd: '/linked',
    base: 'dev',
  })
})

test('missing projects, pending and adopted worktrees never fall back to another checkout', () => {
  expect(remoteGitTarget('east', task, [])).toBeNull()
  expect(
    remoteGitTarget('east', { ...task, workspace: { kind: 'newWorktree' } }, projects),
  ).toBeNull()
  expect(
    remoteGitTarget('east', { ...task, workspace: { ...worktree, adoptedBy: 'next' } }, projects),
  ).toBeNull()
})

test('pending remote actions require the original project, path, base and ownership', () => {
  const selected = { ...task, workspace: worktree }
  const target = remoteGitTarget('east', selected, projects)!
  expect(remoteCheckoutCurrent(target, remoteGitTarget('east', selected, projects))).toBe(true)
  for (const changed of [
    { ...worktree, path: '/other' },
    { ...worktree, baseBranch: 'main' },
    { ...worktree, adoptedBy: 'successor' },
  ]) {
    expect(
      remoteCheckoutCurrent(
        target,
        remoteGitTarget('east', { ...task, workspace: changed }, projects),
      ),
    ).toBe(false)
  }
  expect(
    remoteCheckoutCurrent(
      target,
      remoteGitTarget('east', { ...selected, project_id: 'other' }, projects),
    ),
  ).toBe(false)
  expect(remoteCheckoutCurrent(target, remoteGitTarget('west', selected, projects))).toBe(false)
})

import { expect, test } from 'bun:test'
import { remoteCheckoutCurrent, remoteGitPanelKey, remoteGitTarget } from './remote-git'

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

test('moving a remote project invalidates review without losing checkout recovery', () => {
  const selected = { ...task, workspace: worktree }
  const target = remoteGitTarget('east', selected, projects)!
  const moved = remoteGitTarget('east', selected, [{ id: 'p', path: '/moved' }])!
  expect(moved.daemon).toBe(target.daemon)
  expect(moved.cwd).toBe(target.cwd)
  expect(remoteCheckoutCurrent(target, moved)).toBe(false)
  expect(remoteGitTarget('east', selected, [{ id: 'p', path: '' }])).toBeNull()
})

test('switching workspace kind requires fresh review even at the same path', () => {
  const local = remoteGitTarget('east', task, projects)!
  const linked = remoteGitTarget(
    'east',
    { ...task, workspace: { kind: 'worktree', path: local.cwd } },
    projects,
  )
  expect(linked).not.toBeNull()
  expect(remoteCheckoutCurrent(local, linked)).toBe(false)
})

test('a privacy change invalidates pending actions on a remote checkout', () => {
  const target = remoteGitTarget('east', task, projects)!
  const privateTarget = remoteGitTarget('east', { ...task, incognito: true }, projects)!
  expect(remoteCheckoutCurrent(target, privateTarget)).toBe(false)
  expect(remoteCheckoutCurrent(privateTarget, target)).toBe(false)
})

test('remote Git panel state is remounted when task privacy changes', () => {
  const normal = remoteGitTarget('east', task, projects)!
  const privateTask = remoteGitTarget('east', { ...task, incognito: true }, projects)!
  expect(remoteGitPanelKey(normal, 'task')).not.toBe(remoteGitPanelKey(privateTask, 'task'))
  expect(remoteGitPanelKey(normal, 'task')).not.toBe(remoteGitPanelKey(normal, 'other'))
})

test('chat resolution can follow its own base edit only on the original remote worktree', () => {
  const original = remoteGitTarget('east', { ...task, workspace: worktree }, projects)!
  const updated = { ...task, workspace: { ...worktree, baseBranch: 'release' } }
  const live = remoteGitTarget('east', updated, projects)
  expect(remoteCheckoutCurrent(original, live)).toBe(false)
  expect(remoteCheckoutCurrent(original, live, 'release')).toBe(true)
  expect(remoteCheckoutCurrent(original, live, 'other')).toBe(false)
  expect(remoteCheckoutCurrent(original, remoteGitTarget('west', updated, projects), 'release')).toBe(false)
  expect(remoteCheckoutCurrent(original, { ...live!, cwd: '/moved' }, 'release')).toBe(false)
  expect(remoteCheckoutCurrent(original, { ...live!, incognito: true }, 'release')).toBe(false)
})

test('changing branch or worktree ownership resets review but keeps path-based recovery', () => {
  const workspace = { ...worktree, name: 'linked', branch: 'topic' }
  const original = remoteGitTarget('east', { ...task, workspace }, projects)!
  for (const edit of [{ branch: null }, { branch: 'different' }, { borrowed: true }]) {
    const next = remoteGitTarget('east', { ...task, workspace: { ...workspace, ...edit } }, projects)!
    expect(remoteCheckoutCurrent(original, next)).toBe(false)
    expect(remoteCheckoutCurrent(original, { ...next, base: 'release' }, 'release')).toBe(false)
    expect(remoteGitPanelKey(original, 'task')).not.toBe(remoteGitPanelKey(next, 'task'))
    expect([next.daemon, next.cwd]).toEqual([original.daemon, original.cwd])
  }
})

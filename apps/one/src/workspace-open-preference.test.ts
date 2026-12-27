import { expect, test } from 'bun:test'
import { createOpenPreference, preferredWorkspaceApp, projectOpenPath } from './workspace-open-preference'
import { preferredFileApp } from './git-editor'
import { desktopText } from './desktop-language'

const apps = ['vscode', 'finder', 'zed', 'terminal'].map(id => ({ id }))

test('the project launcher follows the current local checkout and excludes non-local paths', () => {
  const worktree = { kind: 'worktree', path: '/checkout', name: 'feature' } as const
  expect(projectOpenPath(true, undefined, '/focused')).toBe('/focused')
  expect(projectOpenPath(true, { workspace: { kind: 'local' } }, '/repo')).toBe('/repo')
  expect(projectOpenPath(true, { workspace: { kind: 'newWorktree' } }, '/repo')).toBe('/repo')
  expect(projectOpenPath(true, { workspace: worktree }, '/repo')).toBe('/checkout')
  expect(projectOpenPath(true, { workspace: { ...worktree, adoptedBy: 'next' } }, '/repo')).toBeNull()
  expect(projectOpenPath(false, { workspace: worktree }, '/repo')).toBeNull()
  expect(projectOpenPath(false, null, '/repo')).toBeNull()
  expect(projectOpenPath(true, { boss_managed: true, workspace: { kind: 'local' } }, '/repo')).toBeNull()
  expect(projectOpenPath(true, { friend_peer_id: 'peer', workspace: { kind: 'local' } }, '/repo')).toBeNull()
  expect(projectOpenPath(true, undefined)).toBeNull()
})

test('project targets prefer Finder when unavailable and editors retain their own fallback', () => {
  expect(preferredWorkspaceApp(apps, 'missing')?.id).toBe('finder')
  expect(preferredWorkspaceApp(apps.slice(2), null)?.id).toBe('zed')
  expect(preferredWorkspaceApp([], 'finder')).toBeUndefined()
  expect(preferredWorkspaceApp(apps, 'terminal')?.id).toBe('terminal')
  expect(preferredFileApp(apps, 'terminal')?.id).toBe('vscode')
  expect(preferredFileApp(apps, 'zed')?.id).toBe('zed')
  expect(desktopText('en', 'open_in.open', { app: 'VS Code' })).toBe('Open project in VS Code')
  expect(desktopText('ja', 'open_in.choose')).toBe('プロジェクトを開くアプリを選択…')
})

test('One imports the legacy choice lazily and keeps later selections scoped to the preview profile', () => {
  const values = new Map<string, string>()
  let imports = 0
  const make = (profile: string) => createOpenPreference(
    () => profile,
    () => ({
      getItem: key => values.get(key) ?? null,
      setItem: (key, value) => { values.set(key, value) },
    }),
    () => { imports++; return 'terminal' },
  )
  const preference = make('local')
  expect(imports).toBe(0)
  expect(preference.load()).toBe('terminal')
  expect(preference.load()).toBe('terminal')
  expect(values.size).toBe(0)
  preference.choose('zed')
  expect(preference.state.id).toBe('zed')
  expect(make('local').load()).toBe('zed')
  expect(imports).toBe(1)
  expect(make('other').load()).toBe('terminal')
  expect([...values.values()]).toEqual(['zed'])
})

test('disabled preview storage keeps the new target in memory', () => {
  const preference = createOpenPreference(() => 'local', () => { throw new Error('unavailable') }, () => null)
  expect(preference.load()).toBeNull()
  preference.choose('zed')
  expect(preference.load()).toBe('zed')
})

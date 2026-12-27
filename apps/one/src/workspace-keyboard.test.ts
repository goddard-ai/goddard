import { expect, test } from 'bun:test'
import { legacyWorkspaceBases, workspaceBaseMemory } from './workspace-base-memory'
import {
  openWorkspaceOptions,
  stepWorkspace,
  workspaceOptions,
  workspaceKeys,
  workspaceHold,
} from './workspace-keyboard'

test('holding Cmd-Option advances immediately, wraps through the current checkout and ends on either modifier', () => {
  const rows = workspaceOptions(
    'en',
    { kind: 'worktree', branch: 'release', name: 'name', path: '/checkout' },
    true,
  )
  expect(rows.map((row) => row.kind)).toEqual(['local', 'planned', 'current'])
  expect(rows[2]?.label).toBe('Keep current worktree — release')
  const first = openWorkspaceOptions(rows, true)
  expect(first.index).toBe(0)
  expect(stepWorkspace(first, 1).index).toBe(1)
  expect(stepWorkspace(first, -1).index).toBe(2)
  expect(workspaceHold({ metaKey: true, altKey: true })).toBe(true)
  expect(workspaceHold({ metaKey: false, altKey: true })).toBe(false)
  expect(workspaceHold({ metaKey: true, altKey: false })).toBe(false)
})
test('a palette invocation starts on the selected option without arming release', () => {
  const rows = workspaceOptions('en', { kind: 'newWorktree', baseBranch: 'dev' }, true)
  expect(openWorkspaceOptions(rows, false)).toMatchObject({ index: 1, armed: false })
  expect(openWorkspaceOptions(rows, true).index).toBe(0)
  expect(openWorkspaceOptions(workspaceOptions('ja', { kind: 'local' }, true), true).index).toBe(1)
  expect(workspaceOptions('zh-CN', undefined, false).map((row) => row.kind)).toEqual(['local'])
  expect(
    workspaceOptions('en', { kind: 'worktree', name: 'x', path: '/x' }, false).map(
      (row) => row.kind,
    ),
  ).toEqual(['local', 'current'])
})
test('workspace shortcut honors physical Option-N, composition, repeat, chords and unbinding', () => {
  const key = {
    key: 'Dead',
    code: 'KeyN',
    ctrlKey: false,
    shiftKey: false,
    metaKey: true,
    altKey: true,
    isComposing: false,
    repeat: false,
  } as KeyboardEvent
  const defaults = workspaceKeys()
  expect(defaults.hint).toBe('⌥⌘N')
  expect(defaults.match(key)).toBe('toggle')
  expect(defaults.match({ ...key, shiftKey: true } as KeyboardEvent)).toBeNull()
  expect(defaults.match({ ...key, repeat: true } as KeyboardEvent)).toBe('prefix')
  expect(defaults.match({ ...key, isComposing: true } as KeyboardEvent)).toBeNull()
  function profile(operation: string) {
    return workspaceKeys(
      new TextEncoder().encode(
        JSON.stringify({
          schema_version: 1,
          overrides: [
            {
              command_id: 'workspace.toggle_workspace',
              operation,
              context: '',
              sequence: [
                ['cmd', 'j'],
                ['cmd', 'y'],
              ],
            },
          ],
        }),
      ).buffer as ArrayBuffer,
    )
  }
  const custom = profile('replace')
  expect(custom.match(key)).toBeNull()
  expect(custom.hint).toBe('⌘J ⌘Y')
  const press = (letter: string) =>
    custom.match({ ...key, altKey: false, key: letter } as KeyboardEvent)
  expect(press('j')).toBe('prefix')
  custom.reset()
  expect(press('y')).toBeNull()
  expect(press('j')).toBe('prefix')
  expect(press('y')).toBe('toggle')
  expect(profile('unbind').hint).toBeUndefined()
  expect(profile('unbind').match(key)).toBeNull()
})
test('branch recall stays scoped to the project and host and never remembers a physical checkout', () => {
  const values = new Map<string, string>()
  const storage = {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => {
      values.set(key, value)
    },
  }
  const imported = legacyWorkspaceBases({
    project_worktree_bases: { repo: 'release', invalid: 14 },
  })
  expect(imported.size).toBe(1)
  const task = { project_id: 'repo' }
  const local = workspaceBaseMemory('local', task, imported, storage)
  const remote = workspaceBaseMemory('ssh', task, undefined, storage)
  expect(local.read()).toBe('release')
  expect(remote.read()).toBeNull()
  local.remember({ kind: 'newWorktree', baseBranch: 'dev' })
  local.remember({ kind: 'local' })
  local.remember({ kind: 'worktree', name: 'foo', path: '/foo', baseBranch: 'main' })
  remote.remember({ kind: 'newWorktree', baseBranch: 'other' })
  expect(local.read()).toBe('dev')
  expect(remote.read()).toBe('other')
  expect(workspaceBaseMemory('local', { project_id: 'new' }, imported, storage).read()).toBeNull()
  const hidden = workspaceBaseMemory('local', { ...task, incognito: true }, imported, storage)
  hidden.remember({ kind: 'newWorktree', baseBranch: 'private' })
  expect(hidden.read()).toBeNull()
  expect(local.read()).toBe('dev')
})

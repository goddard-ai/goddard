import { expect, test } from 'bun:test'
import {
  readWorkspaceOverrides,
  saveWorkspaceEdit,
  syncBranchNames,
  workspaceSettings,
} from './workspace-settings'

test('parse branch lists like the desktop, keeping the first spelling and order', () => {
  expect(syncBranchNames(' dev, release/1.2 dev\tMain\nmain, ,release/1.2')).toEqual([
    'dev',
    'release/1.2',
    'Main',
    'main',
  ])
  expect(syncBranchNames(' ,  ')).toEqual([])
})
test('workspace overrides are independent, profile-specific and tolerate a corrupt field', () => {
  const values = new Map<string, string>()
  const storage = {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => {
      values.set(key, value)
    },
  }
  const read = () => readWorkspaceOverrides('desktop', storage)
  expect(read()).toEqual({})
  saveWorkspaceEdit('desktop', { defaultWorkspace: 'new_worktree' }, storage)
  expect(read()).toEqual({ defaultWorkspace: 'new_worktree' })
  saveWorkspaceEdit('desktop', { defaultBase: false }, storage)
  saveWorkspaceEdit('desktop', { syncDefault: true }, storage)
  saveWorkspaceEdit('desktop', { syncBranches: ['dev'] }, storage)
  expect(read()).toEqual({
    defaultWorkspace: 'new_worktree',
    defaultBase: false,
    syncDefault: true,
    syncBranches: ['dev'],
  })
  expect(readWorkspaceOverrides('debug', storage)).toEqual({})
  for (const key of values.keys()) {
    if (key.includes('defaultWorkspace')) values.set(key, '"unknown"')
    if (key.includes('syncBranches')) values.set(key, '[1]')
    if (key.includes('defaultBase')) values.set(key, '{')
  }
  expect(read()).toEqual({ syncDefault: true })
  expect(() =>
    saveWorkspaceEdit(
      'desktop',
      { syncDefault: false },
      {
        setItem() {
          throw Error('full')
        },
      },
    ),
  ).toThrow('full')
  expect(read().syncDefault).toBe(true)
})
test('workspace settings search matches translated groups, selector labels and additional branches', () => {
  const sessions = workspaceSettings('en', 'sessions local')
  expect(sessions.mode?.options).toEqual(['Last used workspace', 'Local', 'New worktree'])
  expect(sessions.sync).toBeNull()
  expect(sessions.base).toBeNull()
  expect(workspaceSettings('en', 'git last used base').base?.options).toEqual([
    'Default branch',
    'Last used base',
  ])
  expect(workspaceSettings('en', 'also update these').sync).toBeTruthy()
  for (const locale of ['ja', 'zh-CN'] as const) {
    const all = workspaceSettings(locale, '')
    expect(workspaceSettings(locale, all.mode!.label).mode).toEqual(all.mode)
    expect(workspaceSettings(locale, all.sync!.label).sync).toEqual(all.sync)
  }
})

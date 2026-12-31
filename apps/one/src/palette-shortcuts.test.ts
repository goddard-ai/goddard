import { expect, test } from 'bun:test'
import { paletteShortcuts } from './palette-shortcuts'
import { terminalGridBindings, terminalGridMatcher } from './terminal-find-shortcuts'
import {
  terminalShortcuts,
  terminalShortcutMatcher,
  workspaceShortcutHint,
} from './terminal-shortcuts'

function profile(...overrides: unknown[]) {
  return new TextEncoder().encode(JSON.stringify({ schema_version: 1, overrides }))
    .buffer as ArrayBuffer
}
function key(key: string, metaKey = false) {
  return {
    key,
    code: 'Key' + key.toUpperCase(),
    metaKey,
    altKey: false,
    shiftKey: false,
    ctrlKey: false,
    defaultPrevented: false,
    repeat: false,
    isComposing: false,
  }
}
const sync = {
  command_id: 'app.sync_branch',
  operation: 'add',
  sequence: [
    ['cmd', 'y'],
    ['cmd', 's'],
  ],
}

test('Sync Branch is opt-in, works in both terminal scopes and toggles either picker step', () => {
  expect(workspaceShortcutHint(terminalShortcuts(), 'sync-branch')).toBeUndefined()
  const saved = profile(sync)
  const shell = terminalShortcutMatcher(terminalShortcuts(saved))
  expect(workspaceShortcutHint(shell.bindings, 'sync-branch')).toBe('⌘Y ⌘S')
  const first = key('y', true)
  const last = key('s', true)
  const grid = terminalGridMatcher(terminalGridBindings(saved))
  for (const terminal of [false, true]) {
    expect(shell.match(last, terminal)).toBe('save')
    expect(shell.match(first, terminal)).toBe('prefix')
    expect(shell.match(last, terminal)).toBe('sync-branch')
    expect(grid.match(first, false, terminal)).toBe('prefix')
    expect(grid.match(last, false, terminal)).toBe('sync-branch')
  }
  for (const surface of ['CommandPalette', 'SyncBranch'] as const) {
    const picker = paletteShortcuts(surface, saved)
    expect(picker.match(first, false, 0, 0)).toBe('consume')
    expect(picker.match(last, false, 0, 0)).toBe('sync')
  }
})

test('project quick sync uses its own command even when confirm is assigned a shifted key', () => {
  const saved = profile({
    command_id: 'palette.confirm',
    context: 'CommandPalette > TextInput',
    operation: 'replace',
    sequence: [['shift', 'x']],
  })
  const projects = paletteShortcuts('CommandPalette', saved)
  const branches = paletteShortcuts('SyncBranch', saved)
  const enter = key('Enter')
  const shifted = { ...enter, shiftKey: true }
  expect(projects.match({ ...key('x'), shiftKey: true }, false, 0, 1)).toBe('confirm')
  expect(projects.match(enter, false, 0, 1)).toBeNull()
  expect(projects.match(shifted, false, 0, 1)).toBe('keep')
  expect(projects.match({ ...shifted, repeat: true }, false, 0, 1)).toBe('consume')
  expect(branches.match(shifted, false, 0, 1)).toBeNull()
  expect(branches.match(enter, false, 0, 1)).toBe('confirm')
  expect(branches.match(enter, true, 0, 1)).toBeNull()
  expect(branches.match(enter, false, 0, 0)).toBe('consume')
})

test('branch navigation replaces every alias in scope, retains repeats and resets incomplete confirmations', () => {
  const saved = profile(
    {
      command_id: 'palette.select_next',
      context: 'SyncBranch > TextInput',
      operation: 'replace',
      sequence: [['ctrl', 'j']],
    },
    {
      command_id: 'palette.confirm',
      operation: 'replace',
      sequence: [
        ['cmd', 'u'],
        ['cmd', 'y'],
      ],
    },
  )
  const picker = paletteShortcuts('SyncBranch', saved)
  const projects = paletteShortcuts('CommandPalette', saved)
  for (const event of [key('ArrowDown'), key('Tab'), { ...key('n'), ctrlKey: true }]) {
    expect(picker.match(event, false, 1, 2)).toBeNull()
    expect(projects.match(event, false, 1, 2)).toBe(0)
  }
  expect(picker.match({ ...key('j'), ctrlKey: true, repeat: true }, false, 1, 2)).toBe(0)
  expect(picker.match(key('PageDown'), false, 2, 15)).toBe(9)
  expect(picker.match(key('u', true), false, 1, 2)).toBe('consume')
  picker.reset()
  expect(picker.match(key('y', true), false, 1, 2)).toBeNull()
})

test('conflicting confirm and quick sync commands never start a sync', () => {
  const picker = paletteShortcuts(
    'CommandPalette',
    profile({
      command_id: 'palette.confirm_keep_open',
      operation: 'replace',
      sequence: [['enter']],
    }),
  )
  expect(picker.match(key('Enter'), false, 0, 1)).toBe('consume')
})

test('opening Enter and held confirmations cannot trigger palette actions', () => {
  const keys = paletteShortcuts('CommandPalette')
  expect(keys.match(key('Enter'), false, 0, 1, 249)).toBe('consume')
  expect(keys.match(key('Enter'), false, 0, 1, 250)).toBe('confirm')
  expect(keys.match({ ...key('Enter'), repeat: true }, false, 0, 1)).toBe('consume')
})

test('a conflict with docked Usage never opens Sync Branch', () => {
  const saved = profile({ ...sync, sequence: [['cmd', 'u']] })
  const grid = terminalGridMatcher(terminalGridBindings(saved))
  expect(grid.match(key('u', true), false, true)).toBe('prefix')
})

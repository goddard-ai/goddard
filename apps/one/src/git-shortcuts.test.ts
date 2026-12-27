import { expect, test } from 'bun:test'
import { gitShortcutProfile, gitShortcuts } from './git-shortcuts'

function profile(...overrides: unknown[]) {
  return new TextEncoder().encode(JSON.stringify({ schema_version: 1, overrides }))
    .buffer as ArrayBuffer
}
function cmd(key: string) {
  return { key, metaKey: true, ctrlKey: false, altKey: false, shiftKey: false }
}
const confirm = {
  command_id: 'dialog.commit.confirm',
  operation: 'replace',
  sequence: [
    ['cmd', 'k'],
    ['cmd', 'c'],
  ],
}
const generate = {
  ...confirm,
  command_id: 'dialog.commit.generate',
  sequence: [
    ['secondary', 'k'],
    ['cmd', 'g'],
  ],
}

test('commit and generation share a prefix but dispatch independently with matching hints', () => {
  const dialog = gitShortcuts(gitShortcutProfile('CommitDialog', profile(confirm, generate)))
  expect(dialog.hint('commit')).toBe('⌘K ⌘C')
  expect(dialog.hint('generate')).toBe('⌘K ⌘G')
  expect(dialog.match(cmd('Enter'), false, true)).toBeNull()
  expect(dialog.match(cmd('k'), false, true)).toBe('prefix')
  expect(dialog.match(cmd('c'), false, true)).toBe('commit')
  expect(dialog.match(cmd('k'), false, false)).toBe('prefix')
  expect(dialog.match(cmd('g'), false, false)).toBe('generate')
})

test('input-only changes and unbound commands stay in their catalog contexts', () => {
  const data = profile(
    { ...confirm, context: 'CommitDialog > TextInput' },
    { command_id: 'dialog.git.primary', operation: 'unbind' },
    { command_id: 'git.search_commits', operation: 'replace', sequence: [['cmd', 'j']] },
  )
  const dialog = gitShortcuts(gitShortcutProfile('CommitDialog', data))
  expect(dialog.match(cmd('Enter'), false, true)).toBeNull()
  expect(dialog.match(cmd('Enter'), false, false)).toBe('commit')
  const panel = gitShortcuts(gitShortcutProfile('GitPanel', data))
  expect(panel.hint('primary')).toBeUndefined()
  expect(panel.match(cmd('Enter'), false, true)).toBeNull()
  expect(panel.match(cmd('f'), false, false)).toBeNull()
  expect(panel.match(cmd('j'), false, true)).toBe('search')
})

test('blur, timeout, focus changes and composition cancel partial commits', () => {
  const dialog = gitShortcuts(gitShortcutProfile('CommitDialog', profile(confirm)))
  dialog.match(cmd('k'), false, true, 1)
  expect(dialog.match(cmd('c'), false, true, 1001)).toBeNull()
  dialog.match(cmd('k'), false, true)
  expect(dialog.match(cmd('c'), false, false)).toBeNull()
  dialog.match(cmd('k'), false, true)
  dialog.reset()
  expect(dialog.match(cmd('c'), false, true)).toBeNull()
  dialog.match(cmd('k'), false, true)
  expect(dialog.match(cmd('c'), true, true)).toBeNull()
  expect(dialog.match(cmd('c'), false, true)).toBeNull()
})

test('conflicts, prevented events and auto-repeat cannot trigger a Git operation', () => {
  const panel = gitShortcuts(gitShortcutProfile('GitPanel'))
  expect(panel.hint('primary')).toBe('⌘↩')
  expect(panel.match({ ...cmd('Enter'), repeat: true }, false, true)).toBe('prefix')
  expect(panel.match({ ...cmd('Enter'), defaultPrevented: true }, false, true)).toBeNull()
  expect(panel.match(cmd('Enter'), false, true)).toBe('primary')
  const dialog = gitShortcuts(
    gitShortcutProfile('CommitDialog', profile({ ...generate, sequence: [['cmd', 'enter']] })),
  )
  expect(dialog.match(cmd('Enter'), false, false)).toBe('prefix')
})

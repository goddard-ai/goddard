import type { ConnectionStateListener } from '@waku/client'
import { beginGitOperation } from './git-operation'
import { expect, test } from 'bun:test'
import { gitFilterKey, gitSettingsKey, gitControlKey, gitShortcutProfile, gitShortcuts, watchGitShortcutScope } from './git-shortcuts'

function profile(...overrides: unknown[]) {
  return new TextEncoder().encode(JSON.stringify({ schema_version: 1, overrides })).buffer as ArrayBuffer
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

const enter = { ...cmd('Enter'), metaKey: false }
const escape = { ...enter, key: 'Escape' }
test('Git confirmation cards keep Enter on the focused button and isolate the panel shortcut', () => {
  const shortcuts = gitShortcuts(gitShortcutProfile('GitPanelModal'))
  expect(gitControlKey(shortcuts, enter, false, false)).toBe('confirmModal')
  expect(gitControlKey(shortcuts, enter, false, true)).toBeNull()
  expect(gitControlKey(shortcuts, { ...enter, key: ' ' }, false, true)).toBeNull()
  expect(gitControlKey(shortcuts, escape, false, true)).toBe('dismissModal')
  expect(gitControlKey(shortcuts, cmd('Enter'), false, false)).toBeNull()
  expect(gitControlKey(shortcuts, enter, true, false)).toBeNull()
  expect(gitControlKey(shortcuts, { ...enter, repeat: true }, false, false)).toBe('prefix')
  expect(gitControlKey(shortcuts, { ...enter, repeat: true }, false, true)).toBe('prefix')
})

test('modal shortcuts follow their own profile and cannot resume across dialogs', () => {
  const data = profile(
    { ...confirm, command_id: 'dialog.git.confirm', context: 'GitPanelModal' },
    {
      command_id: 'dialog.git.dismiss',
      context: 'GitPanelModal',
      operation: 'replace',
      sequence: [['cmd', 'd']],
    },
  )
  const keys = gitShortcutProfile('GitPanelModal', data)
  const commitAll = gitShortcuts(keys)
  const discard = gitShortcuts(keys)
  expect(gitControlKey(commitAll, enter, false, false)).toBeNull()
  expect(gitControlKey(commitAll, escape, false, false)).toBeNull()
  expect(gitControlKey(commitAll, cmd('d'), false, true)).toBe('dismissModal')
  expect(gitControlKey(commitAll, cmd('k'), false, false)).toBe('prefix')
  expect(gitControlKey(discard, cmd('c'), false, false)).toBeNull()
  expect(gitControlKey(commitAll, cmd('c'), false, false)).toBe('confirmModal')
  expect(gitShortcuts(gitShortcutProfile('GitPanel', data)).match(cmd('Enter'), false, true)).toBe(
    'primary',
  )
})

test('an ambiguous or unbound Git confirmation never falls back to confirming on Enter', () => {
  const conflict = profile({
    command_id: 'dialog.git.dismiss',
    operation: 'add',
    sequence: [['enter']],
  })
  const unbound = profile({ command_id: 'dialog.git.confirm', operation: 'unbind' })
  for (const data of [conflict, unbound]) {
    const keys = gitShortcuts(gitShortcutProfile('GitPanelModal', data))
    expect(gitControlKey(keys, enter, false, false)).not.toBe('confirmModal')
  }
})

test('archive confirms by default, preserves focused buttons and follows archive profile overrides', () => {
  const keys = gitShortcuts(gitShortcutProfile('ArchiveDialog'))
  expect(gitControlKey(keys, enter, false, false)).toBe('confirmArchive')
  expect(gitControlKey(keys, enter, false, true)).toBeNull()
  expect(gitControlKey(keys, escape, false, true)).toBe('dismissArchive')
  const custom = gitShortcuts(
    gitShortcutProfile(
      'ArchiveDialog',
      profile({
        command_id: 'dialog.archive.confirm',
        operation: 'replace',
        sequence: [['cmd', 'j']],
      }),
    ),
  )
  expect(gitControlKey(custom, enter, false, false)).toBeNull()
  expect(gitControlKey(custom, cmd('j'), false, false)).toBe('confirmArchive')
})

test('Git panel dismissal respects custom shortcuts without changing modal dismissal', () => {
  const data = profile({
    command_id: 'dialog.git.dismiss',
    context: 'GitPanel',
    operation: 'replace',
    sequence: [['cmd', 'j']],
  })
  const panel = gitShortcuts(gitShortcutProfile('GitPanel', data))
  const escape = { ...cmd('Escape'), metaKey: false }
  expect(panel.match(escape, false, false)).toBeNull()
  expect(panel.match(cmd('j'), true, false)).toBeNull()
  expect(panel.match(cmd('j'), false, false)).toBe('dismissPanel')
  expect(gitShortcuts(gitShortcutProfile('GitPanelModal', data)).match(escape, false, false)).toBe(
    'dismissModal',
  )
})

test('Git settings leaves filter editing native and dismisses one layer at a time', () => {
  const shortcuts = gitShortcuts(gitShortcutProfile('GitSettingsPage'))
  const esc = { ...cmd('Escape'), metaKey: false }
  for (const key of ['a', 'c'])
    expect(gitSettingsKey(shortcuts, cmd(key), false, true, true, true)).toBeNull()
  expect(gitSettingsKey(shortcuts, cmd('a'), false, false, false, false)).toBe('selectRows')
  expect(gitSettingsKey(shortcuts, cmd('c'), false, false, false, true)).toBe('copy')
  expect(gitSettingsKey(shortcuts, cmd('f'), false, true, false, false)).toBe('focusFilter')
  expect(gitSettingsKey(shortcuts, esc, true, true, true, true)).toBeNull()
  expect(gitSettingsKey(shortcuts, esc, false, true, true, true)).toBe('clearFilter')
  expect(gitSettingsKey(shortcuts, esc, false, true, false, true)).toBe('dismissSelection')
  expect(gitSettingsKey(shortcuts, esc, false, true, false, false)).toBeNull()
  expect(
    gitSettingsKey(shortcuts, { ...cmd('c'), shiftKey: true }, false, false, false, true),
  ).toBeNull()
})

test('Git settings honors scoped chords, Option letters and unbinding', () => {
  const context = 'GitSettingsPage'
  const shortcuts = gitShortcuts(
    gitShortcutProfile(
      context,
      profile(
        { ...confirm, context, command_id: 'projects.select_all' },
        { context, command_id: 'projects.focus_filter', operation: 'replace', sequence: [['alt', 'p']] },
        { context, command_id: 'projects.dismiss_layer', operation: 'unbind' },
      ),
    ),
  )
  const match = (event: Parameters<typeof gitSettingsKey>[1]) =>
    gitSettingsKey(shortcuts, event, false, false, false, true)
  expect(match(cmd('a'))).toBeNull()
  expect(match(cmd('k'))).toBe('prefix')
  expect(match(cmd('c'))).toBe('selectRows')
  expect(match(cmd('k'))).toBe('prefix')
  shortcuts.reset()
  expect(match(cmd('c'))).toBe('copy')
  expect(match(cmd('f'))).toBeNull()
  expect(match({ ...cmd('π'), code: 'KeyP', metaKey: false, altKey: true })).toBe('focusFilter')
  expect(match({ ...cmd('Escape'), metaKey: false })).toBeNull()
})

test('Projects toggle, tab and filter bindings stay separate from Git settings', () => {
  const global = gitShortcuts(gitShortcutProfile(''))
  expect(global.match({ ...cmd('p'), shiftKey: true }, false, false)).toBe('toggleProjects')
  const data = profile({
    command_id: 'projects.focus_filter',
    context: 'ProjectsPage',
    operation: 'replace',
    sequence: [['cmd', 'j']],
  })
  const page = gitShortcuts(gitShortcutProfile('ProjectsPage', data))
  expect(page.match(cmd('f'), false, false)).toBeNull()
  expect(page.match(cmd('j'), false, true)).toBe('filterProjects')
  expect(page.match({ ...cmd('1'), altKey: true }, false, true)).toBe('issues')
  expect(page.match({ ...cmd('2'), altKey: true }, false, false)).toBe('pulls')
  expect(page.match({ ...cmd('Escape'), metaKey: false }, false, true)).toBe('dismissProjects')
  expect(gitShortcuts(gitShortcutProfile('GitSettingsPage', data)).match(cmd('f'), false, true)).toBe(
    'focusFilter',
  )
})

test('last created issue uses the global Command Option I binding and respects replacement', () => {
  const global = gitShortcuts(gitShortcutProfile(''))
  expect(global.match({ ...cmd('i'), altKey: true }, false, false)).toBe('viewIssue')
  const replacement = gitShortcuts(gitShortcutProfile('', profile({
    command_id: 'app.open_created_issue', operation: 'replace', sequence: [['cmd', 'j']],
  })))
  expect(replacement.match(cmd('j'), false, false)).toBe('viewIssue')
  expect(replacement.match({ ...cmd('i'), altKey: true }, false, false)).toBeNull()
})

test('a Git chord cannot outlive a socket or another operation on the reviewed checkout', () => {
  const keys = gitShortcuts(gitShortcutProfile('GitPanel', profile({
    ...confirm, command_id: 'dialog.git.primary',
  })))
  const checkout = 'ssh/east/review'
  const listeners = new Set<ConnectionStateListener>()
  const stop = watchGitShortcutScope({
    subscribeConnectionState(listener) {
      listeners.add(listener)
      listener('connected')
      return () => listeners.delete(listener)
    },
  }, checkout, keys.reset)
  const start = () => expect(keys.match(cmd('k'), false, true)).toBe('prefix')
  const finish = () => keys.match(cmd('c'), false, true)
  start()
  listeners.forEach(listener => listener('disconnected'))
  listeners.forEach(listener => listener('connected'))
  expect(finish()).toBeNull()
  start()
  beginGitOperation(checkout, 'commit')!()
  expect(finish()).toBeNull()
  start()
  beginGitOperation('ssh/west/review', 'commit')!()
  expect(finish()).toBe('primary')
  start()
  stop()
  expect(listeners.size).toBe(0)
  expect(finish()).toBeNull()
})

test('panel and commit shortcuts preserve focused buttons and match physical Option letters', () => {
  for (const [surface, command_id, action] of [
    ['GitPanel', 'dialog.git.primary', 'primary'],
    ['CommitDialog', 'dialog.commit.confirm', 'commit'],
  ] as const) {
    const keys = gitShortcuts(gitShortcutProfile(surface, profile(
      { command_id, operation: 'replace', sequence: [['enter']] },
      { command_id, operation: 'add', sequence: [['alt', 'p']] },
    )))
    expect(gitControlKey(keys, enter, false, true)).toBeNull()
    expect(gitControlKey(keys, { ...enter, repeat: true }, false, true)).toBe('prefix')
    expect(gitControlKey(keys, enter, false, false)).toBe(action)
    const option = { ...enter, key: 'π', code: 'KeyP', altKey: true }
    expect(gitControlKey(keys, option, false, false, true)).toBe(action)
    expect(gitControlKey(keys, option, true, false, true)).toBeNull()
  }
})

test('Inbox clears a focused filter before dismissal and honors remapped dismissal', () => {
  const escape = { ...cmd('Escape'), metaKey: false }
  const keys = gitShortcuts(gitShortcutProfile('InboxPage'))
  expect(gitFilterKey(keys, escape, true, true, true)).toBeNull()
  expect(gitFilterKey(keys, escape, false, true, true)).toBe('clearFilter')
  expect(gitFilterKey(keys, escape, false, true, false)).toBe('dismissInbox')
  expect(gitFilterKey(keys, escape, false, false, true)).toBe('dismissInbox')
  const custom = gitShortcuts(gitShortcutProfile('InboxPage', profile({
    command_id: 'inbox.dismiss', operation: 'replace', sequence: [['cmd', 'q'], ['cmd', 'd']],
  })))
  expect(gitFilterKey(custom, escape, false, true, true)).toBe('clearFilter')
  expect(gitFilterKey(custom, escape, false, true, false)).toBeNull()
  expect(gitFilterKey(custom, cmd('q'), false, true, false)).toBe('prefix')
  custom.reset()
  expect(gitFilterKey(custom, cmd('d'), false, true, false)).toBeNull()
  expect(gitFilterKey(custom, cmd('q'), false, false, false)).toBe('prefix')
  expect(gitFilterKey(custom, cmd('d'), false, false, false)).toBe('dismissInbox')
})

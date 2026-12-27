import { expect, test } from 'bun:test'
import { terminalHtmlWithFont } from './terminal-font'
import { terminalShortcutMatcher, terminalShortcuts } from './terminal-shortcuts'

function profile(...overrides: unknown[]) {
  return terminalShortcuts(
    new TextEncoder().encode(JSON.stringify({ schema_version: 1, overrides }))
      .buffer as ArrayBuffer,
  )
}

function cmd(key: string) {
  return {
    key,
    code: 'Key' + key.toUpperCase(),
    metaKey: true,
    ctrlKey: false,
    altKey: false,
    shiftKey: false,
    repeat: false,
    isComposing: false,
    defaultPrevented: false,
  }
}
const split = { ...cmd('∂'), code: 'KeyD', altKey: true }

test('terminal defaults leave shell keys alone and recognize Option-D on macOS', () => {
  const { match } = terminalShortcutMatcher(terminalShortcuts())
  expect(match(cmd('t'))).toBe('new')
  expect(match({ ...cmd('t'), shiftKey: true })).toBe('cycle')
  expect(match(cmd('j'))).toBe('focus')
  expect(match(split)).toBe('split')
  expect(match({ ...split, shiftKey: true })).toBeNull()
  expect(match({ ...cmd('t'), metaKey: false })).toBeNull()
  expect(match({ ...cmd('d'), metaKey: false, ctrlKey: true })).toBeNull()
  expect(match({ ...cmd('t'), repeat: true })).toBe('prefix')
  expect(match({ ...split, isComposing: true })).toBeNull()
})

test('terminal overrides survive WebKit serialization and stay scoped to normal tasks', () => {
  const bindings = profile(
    { command_id: 'terminal.new', operation: 'replace', sequence: [['cmd', 'u']] },
    { command_id: 'terminal.new', operation: 'add', context: 'BossChat', sequence: [['cmd', 'b']] },
    { command_id: 'terminal.split', operation: 'unbind' },
    {
      command_id: 'terminal.split_down',
      operation: 'add',
      sequence: [['cmd', 'alt', 'shift', 'd']],
    },
    { command_id: 'workspace.focus_terminal', operation: 'unbind', context: '!BossChat' },
    { command_id: 'terminal.new', operation: 'add', sequence: [['cmd', '</script>$&']] },
  )
  const html = terminalHtmlWithFont(
    '<script type="module">start()</script>',
    { family: null, size: 13 },
    undefined,
    bindings,
  )
  expect(html).not.toContain('</script>$&')
  const serialized = html.split('window.terminalShortcuts=')[1]!.split(';start()')[0]!
  expect(JSON.parse(serialized)).toEqual(bindings)
  const { match } = terminalShortcutMatcher(JSON.parse(serialized))
  expect(match(cmd('t'))).toBeNull()
  expect(match(cmd('b'))).toBeNull()
  expect(match(cmd('j'))).toBeNull()
  expect(match(cmd('u'))).toBe('new')
  expect(match(split)).toBeNull()
  expect(match({ ...split, shiftKey: true })).toBe('split-down')
})

test('terminal chords cancel on blur or composition and conflicts never dispatch', () => {
  const { match, reset } = terminalShortcutMatcher(
    profile(
      {
        command_id: 'terminal.split_down',
        operation: 'add',
        sequence: [
          ['ctrl', 'x'],
          ['cmd', 'd'],
        ],
      },
      { command_id: 'terminal.split', operation: 'add', sequence: [['cmd', 't']] },
    ),
  )
  const prefix = { ...cmd('x'), metaKey: false, ctrlKey: true }
  expect(match(cmd('t'))).toBe('prefix')
  expect(match(prefix)).toBe('prefix')
  reset()
  expect(match(cmd('d'))).toBeNull()
  match(prefix)
  expect(match({ ...cmd('d'), isComposing: true })).toBeNull()
  expect(match(cmd('d'))).toBeNull()
  match(prefix)
  expect(match(cmd('d'))).toBe('split-down')
})

import { expect, test } from 'bun:test'
import { terminalCommandShortcuts } from './terminal-command-shortcuts'

function profile(...overrides: unknown[]) {
  return terminalCommandShortcuts(
    new TextEncoder().encode(
      JSON.stringify({
        schema_version: 1,
        overrides,
      }),
    ).buffer as ArrayBuffer,
  )
}

function key(key: string, metaKey = false) {
  return { key, metaKey, ctrlKey: false, altKey: false, shiftKey: false }
}

const context = 'TerminalCommandBar > TextInput'
const run = {
  command_id: 'terminal.command_bar.run',
  operation: 'replace',
  context,
  sequence: [
    ['cmd', 'k'],
    ['cmd', 'r'],
  ],
}

test('terminal command defaults preserve the footer, and Run is input-only', () => {
  const keys = profile()
  expect(keys.hint('confirm')).toBe('↵')
  expect(keys.hint('run')).toBe('⌘↵')
  expect(keys.hint('dismiss')).toBe('Esc')
  expect(keys.match(key('Enter', true), false, false)).toBeNull()
  expect(keys.match(key('Escape'), false, false)).toBe('dismiss')
  expect(keys.match({ ...key('Enter', true), repeat: true }, false)).toBe('prefix')
  expect(keys.match({ ...key('Enter'), defaultPrevented: true }, false)).toBeNull()
})

test('Insert and Run share a chord prefix without executing a partial, stale or composing sequence', () => {
  const keys = profile(run, {
    ...run,
    command_id: 'terminal.command_bar.confirm',
    sequence: [
      ['cmd', 'k'],
      ['cmd', 'i'],
    ],
  })
  expect(keys.hint('confirm')).toBe('⌘K ⌘I')
  expect(keys.hint('run')).toBe('⌘K ⌘R')
  expect(keys.match(key('Enter'), false)).toBeNull()
  expect(keys.match(key('Enter', true), false)).toBeNull()
  const start = () => expect(keys.match(key('k', true), false)).toBe('prefix')
  const finish = () => keys.match(key('r', true), false)
  start()
  keys.reset()
  expect(finish()).toBeNull()
  start()
  expect(keys.match(key('r', true), true)).toBeNull()
  expect(finish()).toBeNull()
  start()
  expect(keys.match(key('i', true), false)).toBe('confirm')
  start()
  expect(finish()).toBe('run')
  expect(finish()).toBeNull()
})

test('unbound and conflicting commands cannot send shell input or cross focus scopes', () => {
  const keys = profile(
    { ...run, operation: 'unbind' },
    { ...run, command_id: 'terminal.command_bar.dismiss', sequence: [['ctrl', 'g']] },
  )
  expect(keys.hint('run')).toBeUndefined()
  expect(keys.hint('dismiss')).toBe('⌃G')
  expect(keys.match(key('Enter', true), false)).toBeNull()
  expect(keys.match(key('Escape'), false)).toBeNull()
  expect(keys.match(key('Escape'), false, false)).toBe('dismiss')
  expect(keys.match({ ...key('g'), ctrlKey: true }, false)).toBe('dismiss')
  const collision = profile({ ...run, sequence: [['enter']] })
  expect(collision.match(key('Enter'), false)).toBe('prefix')
})

test('Close stays scoped to the floating command editor and cannot also run its text', () => {
  const saved = new TextEncoder().encode(
    JSON.stringify({
      overrides: [
        { command_id: 'app.close_window', operation: 'unbind' },
        { command_id: 'terminal.close_docked', operation: 'replace', sequence: [['cmd', 'y']] },
        { command_id: 'terminal.dismiss_docked', operation: 'add', sequence: [['cmd', 'enter']] },
      ],
    }),
  ).buffer as ArrayBuffer
  const floating = terminalCommandShortcuts(saved, true)
  expect(floating.match(key('y', true), false)).toBe('close')
  expect(floating.match(key('Enter', true), false)).toBe('run')
  expect(floating.match(key('Escape'), false)).toBe('dismiss')
  expect(terminalCommandShortcuts(saved).match(key('y', true), false)).toBeNull()
  const collision = profile({
    command_id: 'app.close_window',
    operation: 'replace',
    sequence: [['cmd', 'enter']],
  })
  expect(collision.match(key('Enter', true), false)).toBe('prefix')
})

import { expect, test } from 'bun:test'
import {
  applyTerminalShellEvent,
  initialTerminalShell,
  successfulTerminalCompletion,
  terminalCancelFocus,
  terminalCloseReason,
} from './terminal-shell-state'

test('tracks shell cwd and command results without treating the initial prompt as a completed command', () => {
  const initial = { workingDirectory: '/repo', running: false, lastExit: null }
  expect(applyTerminalShellEvent(initial, { type: 'end', code: 1 })).toBe(initial)
  const moved = applyTerminalShellEvent(initial, { type: 'cwd', path: '/repo/sub' })
  const running = applyTerminalShellEvent(moved, { type: 'begin' })
  expect(running).toEqual({ workingDirectory: '/repo/sub', running: true, lastExit: null })
  expect(applyTerminalShellEvent(running, { type: 'end', code: 7 })).toEqual({
    workingDirectory: '/repo/sub',
    running: false,
    lastExit: 7,
  })
  expect(applyTerminalShellEvent(initial, { type: 'command-exit', code: 0 }).lastExit).toBe(0)
})

test('only real successful command endings create completion signals', () => {
  const idle = { workingDirectory: '/repo', running: false, lastExit: null }
  const running = { ...idle, running: true }
  expect(successfulTerminalCompletion(idle, { type: 'end', code: 0 })).toBe(false)
  expect(successfulTerminalCompletion(running, { type: 'end', code: 0 })).toBe(true)
  expect(successfulTerminalCompletion(running, { type: 'end', code: 1 })).toBe(false)
  expect(successfulTerminalCompletion(idle, { type: 'command-exit', code: 0 })).toBe(true)
  expect(successfulTerminalCompletion(running, { type: 'begin' })).toBe(false)
})

test('a launched command stays busy through the shell startup prompt', () => {
  const launched = initialTerminalShell('/repo', true)
  const prompt = { type: 'end', code: 0 } as const
  const moved = applyTerminalShellEvent(launched, { type: 'cwd', path: '/repo/sub' })
  expect(applyTerminalShellEvent(moved, prompt)).toBe(moved)
  expect(successfulTerminalCompletion(moved, prompt)).toBeFalse()
  expect(terminalCloseReason([{ shell: moved, exited: false }], true)).toBe('running')
  const ended = applyTerminalShellEvent(moved, { type: 'command-exit', code: 1 })
  expect(ended).toEqual({ workingDirectory: '/repo/sub', running: false, lastExit: 1 })
  const begun = applyTerminalShellEvent(launched, { type: 'begin' })
  expect(successfulTerminalCompletion(begun, prompt)).toBeTrue()
  expect(applyTerminalShellEvent(begun, prompt).running).toBeFalse()
})

test('close only considers live panes in the requested selection', () => {
  const idle = { shell: initialTerminalShell('/repo', false), exited: false }
  const busy = { shell: applyTerminalShellEvent(idle.shell, { type: 'begin' }), exited: false }
  expect(terminalCloseReason([idle], true)).toBeNull()
  expect(terminalCloseReason([idle, busy], true)).toBe('running')
  expect(terminalCloseReason([idle, { ...busy, exited: true }], true)).toBeNull()
  expect(terminalCloseReason([idle], false)).toBe('unknown')
  expect(
    terminalCloseReason(
      [
        { ...busy, exited: true },
        { ...idle, deferred: true },
      ],
      false,
    ),
  ).toBeNull()
})

test('restored panes require a live shell signal before closing without confirmation', () => {
  const shell = { ...initialTerminalShell('/repo', false), initial: 'restoring' as const }
  const reason = (next: ReturnType<typeof initialTerminalShell>) =>
    terminalCloseReason([{ shell: next, exited: false }], true)
  expect(reason(shell)).toBe('unknown')
  expect(reason(applyTerminalShellEvent(shell, { type: 'cwd', path: '/repo' }))).toBeNull()
  expect(reason(applyTerminalShellEvent(shell, { type: 'end', code: 0 }))).toBeNull()
  expect(reason(applyTerminalShellEvent(shell, { type: 'begin' }))).toBe('running')
})

test('a disconnect invalidates an idle prompt and keeps a tracked command busy', () => {
  const idle = initialTerminalShell('/repo', false)
  const disconnected = applyTerminalShellEvent(idle, { type: 'disconnected' })
  expect(terminalCloseReason([{ shell: disconnected, exited: false }], true)).toBe('unknown')
  const busy = applyTerminalShellEvent(idle, { type: 'begin' })
  expect(applyTerminalShellEvent(busy, { type: 'disconnected' })).toBe(busy)
})

test('cancelling a close returns to a visible target or falls back to the composer', () => {
  const panes = ['anchor', 'split']
  const visible = (id: string) => id === 'split'
  expect(terminalCancelFocus(panes, 'split', () => true)).toBe('split')
  expect(terminalCancelFocus(panes, 'anchor', visible)).toBe('split')
  expect(terminalCancelFocus(['split'], 'other', () => true)).toBe('split')
  expect(terminalCancelFocus(['anchor'], 'split', visible)).toBeUndefined()
  expect(terminalCancelFocus(null, 'split', visible)).toBeUndefined()
})

import { expect, test } from 'bun:test'
import { applyTerminalShellEvent, successfulTerminalCompletion } from './terminal-shell-state'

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

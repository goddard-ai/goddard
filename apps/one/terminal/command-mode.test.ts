import { expect, test } from 'bun:test'
import { commandMode, commandModeMonitor } from './command-mode'

test('a command bar receives the current paste mode and only changes while it is visible', () => {
  let alternate = false
  let bracketed = true
  let reads = 0
  const screen = {
    usingAltScreen: () => {
      reads++
      return alternate
    },
    bracketedPaste: () => bracketed,
  }
  const updates: unknown[] = []
  const monitor = commandModeMonitor(screen, (message) => updates.push(message))
  monitor.refresh()
  expect(reads).toBe(0)
  monitor.observe(1)
  monitor.refresh()
  alternate = true
  monitor.refresh()
  expect(commandMode(screen)).toBe('alternate')
  bracketed = false
  monitor.refresh()
  alternate = false
  monitor.refresh()
  expect(commandMode(screen)).toBe('plain')
  monitor.observe(null)
  const stopped = reads
  bracketed = true
  monitor.refresh()
  expect(reads).toBe(stopped)
  monitor.observe(2)
  monitor.observe(3)
  expect(updates).toEqual([
    { type: 'commandMode', watch: 1, bracketed: true },
    { type: 'commandMode', watch: 1, bracketed: false },
    { type: 'commandMode', watch: 2, bracketed: true },
    { type: 'commandMode', watch: 3, bracketed: true },
  ])
})

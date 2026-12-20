import { expect, test } from 'bun:test'
import {
  confirmedTerminalRow,
  terminalRows,
  terminalSidebarAge,
  withoutTerminal,
} from './terminal-sidebar'
import { splitPane } from './terminal-panes'
const item = (id: string, pinned = false, running = false, lastExit: number | null = null) => ({
  id,
  pinned,
  shell: { running, lastExit },
})
const groups = splitPane(splitPane([], 'a', 'b', false), 'a', 'c', true)
test('terminal age uses desktop thresholds and tolerates unknown or future start times', () => {
  const start = 1_000_000
  expect(
    [0, 60, 3600, 86400].map((seconds) => terminalSidebarAge(start, start + seconds * 1000)),
  ).toEqual(['just now', '1m', '1h', '1d'])
  expect(terminalSidebarAge(start, start - 1000)).toBe('just now')
  expect(terminalSidebarAge(undefined, start)).toBeNull()
})
test('one row per group with stable pinned ordering and aggregate shell activity', () => {
  const items = [
    item('x'),
    item('a', true),
    item('y', true),
    item('b', false, false, 7),
    item('z'),
    item('c', false, true),
  ]
  const rows = terminalRows(items, groups)
  expect(rows.map((row) => row.anchor.id)).toEqual(['a', 'y', 'x', 'z'])
  expect(rows[0].members.map((item) => item.id)).toEqual(['a', 'b', 'c'])
  expect(rows[0].running).toBe(true)
  items[5].shell.running = false
  expect(terminalRows(items, groups)[0]).toMatchObject({ running: false, lastExit: 7 })
})
test('anchor close promotes the oldest sibling into its pinned slot, independent of geometry', () => {
  const items = [item('a', true), item('x'), item('b'), item('c')]
  const members = terminalRows(items, groups)[0].members
  expect(withoutTerminal(items, members, ['a'])).toEqual([item('b', true), item('x'), item('c')])
  expect(withoutTerminal(items, members, ['c'])).toEqual(items.slice(0, 3))
  expect(withoutTerminal(items, members, ['a', 'b', 'c'])).toEqual([item('x')])
  expect(items[2].pinned).toBe(false)
})

test('group confirmation cannot remove a replacement shell or a regrouped sibling', () => {
  const rows = terminalRows([item('a'), item('b'), item('c'), item('x')], groups)
  expect(confirmedTerminalRow(rows, ['a', 'b', 'c'])).toBe(rows[0])
  expect(confirmedTerminalRow(rows, ['a', 'b', 'x'])).toBeUndefined()
  expect(confirmedTerminalRow(rows, ['a', 'b'])).toBeUndefined()
  expect(confirmedTerminalRow(rows, ['a', 'b', 'c', 'x'])).toBeUndefined()
  expect(confirmedTerminalRow(rows, ['b'])).toBe(rows[0])
  expect(confirmedTerminalRow(rows, ['gone'])).toBeUndefined()
})

test('a successful pane can supply the unread status for its group', () => {
  const rows = terminalRows(
    [{ ...item('a'), unreadCompletion: true }, item('b', false, false, 0)],
    groups,
  )
  expect(rows[0].unread).toBe(true)
  expect(
    terminalRows([{ ...item('a'), unreadCompletion: true }, item('b')], groups)[0].unread,
  ).toBe(false)
})

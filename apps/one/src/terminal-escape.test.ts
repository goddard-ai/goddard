import { expect, test } from 'bun:test'
import { createTerminalEscape, terminalEscapeGroup } from '../terminal/escape'

test('docked Escape hides idle shells and passes the first press to a running shell', () => {
  const escape = createTerminalEscape()
  expect(escape.press(10)).toBe('ignore')
  escape.configure(true, false)
  expect(escape.press(10)).toBe('hide')
  escape.configure(true, true)
  expect(escape.press(100)).toBe('arm')
  expect(escape.press(3099)).toBe('hide')
  expect(escape.press(4000)).toBe('arm')
  expect(escape.expire(6999)).toBe(false)
  expect(escape.expire(7000)).toBe(true)
  expect(escape.press(7001)).toBe('arm')
  escape.configure(false, true)
  expect(escape.press(7002)).toBe('ignore')
  escape.configure(true, true)
  expect(escape.press(7003)).toBe('arm')
  escape.configure(true, true, 9000)
  expect(escape.deadline()).toBe(9000)
  expect(escape.press(8999)).toBe('hide')
})

test('Escape in an idle split confirms a busy sibling without typing into the idle shell', () => {
  const panes = [
    { id: 'editor', shell: { running: true } },
    { id: 'prompt', shell: { running: false } },
    { id: 'other', shell: { running: true } },
  ]
  const members = ['editor', 'prompt']
  const idle = createTerminalEscape()
  const editor = createTerminalEscape()
  const group = terminalEscapeGroup(panes, members, null)
  idle.configure(true, false, group.deadline, group.busy)
  expect(idle.press(100)).toBe('arm-only')
  const arm = { id: 'prompt', deadline: idle.deadline() }
  const next = terminalEscapeGroup(panes, members, arm)
  editor.configure(true, true, next.deadline, next.busy)
  expect(editor.press(3099)).toBe('hide')
  expect(terminalEscapeGroup(panes, ['other'], arm)).toEqual({ busy: true, deadline: 0 })
  expect(terminalEscapeGroup(panes, ['prompt'], arm)).toEqual({ busy: false, deadline: 0 })
  panes[0]!.shell.running = false
  expect(terminalEscapeGroup(panes, members, arm)).toEqual({ busy: false, deadline: 0 })
})

test('a busy split passes through only the first press and an expired second press re-arms', () => {
  const escape = createTerminalEscape()
  escape.configure(true, true, 0, true)
  expect(escape.press(100)).toBe('arm')
  escape.configure(true, false, 3100, true)
  expect(escape.press(3100)).toBe('arm-only')
  expect(escape.press(3101)).toBe('hide')
  escape.configure(false, false, 5000, true)
  expect(escape.press(4000)).toBe('ignore')
})

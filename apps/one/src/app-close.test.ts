import { expect, test } from 'bun:test'
import {
  handleWindowClose,
  closeMessage,
  closeRequests,
  closeWarning,
  type CloseWarning,
} from './app-close'
import { closeBindings, closeMatcher } from './close-shortcuts'

const running = { exited: false, shell: { running: true } }
const quit: CloseWarning = { intent: 'quit', sessions: 2, terminals: 1 }
const hide: CloseWarning = { intent: 'hide', sessions: 1, terminals: 3 }

test('only local owned work contributes to a close warning, including background tasks', () => {
  expect(
    closeWarning(
      'quit',
      true,
      [
        { status: 'working' },
        { status: 'connecting' },
        { status: 'waiting' },
        { status: 'background' },
        { status: 'idle' },
        { status: 'failed' },
        { status: 'working', friend_peer_id: 'friend' },
      ],
      [
        running,
        { ...running, remote: {} },
        { ...running, exited: true },
        { ...running, deferred: true },
        { ...running, shell: { running: false } },
      ],
    ),
  ).toEqual({ ...quit, sessions: 4 })
  expect(closeWarning('hide', false, [{ status: 'working' }], [running])).toBeNull()
  expect(closeWarning('quit', true, [{ status: 'idle' }], [])).toBeNull()
  expect(closeWarning('hide', true, [], [running])).toEqual({
    intent: 'hide',
    sessions: 0,
    terminals: 1,
  })
})

test('window close keeps work alive while quit explains each applicable consequence', () => {
  expect(closeMessage('en', hide)).toEqual({
    title: 'Close this window?',
    label: 'Close Window',
    lines: [
      '1 task still has work in progress.',
      '3 terminals are running commands.',
      'The window hides — work keeps running in the background.',
    ],
  })
  expect(closeMessage('en', quit)).toEqual({
    title: 'Quit Goddard?',
    label: 'Quit Goddard',
    lines: [
      '2 tasks still have work in progress.',
      '1 terminal is running a command.',
      'Tasks on this computer stop running — you can resume them when you reopen Goddard.',
      'Terminal processes die with the app.',
    ],
  })
  expect(closeMessage('ja', { ...quit, terminals: 0 }).lines).toHaveLength(2)
  expect(closeMessage('zh-CN', { ...quit, sessions: 0 }).lines).toHaveLength(2)
})

test('only the current dialog can approve a native request, including repeated intents', async () => {
  const gate = closeRequests()
  const first = gate.ask(hide)
  const second = gate.ask(quit)
  expect(await first).toBe(false)
  expect(gate.answer(hide, true)).toBe(false)
  const snapshot = { ...quit }
  const third = gate.ask(snapshot)
  expect(await second).toBe(false)
  expect(gate.answer(quit, true)).toBe(false)
  expect(gate.answer(snapshot, true)).toBe(true)
  expect(await third).toBe(true)
  expect(gate.answer(snapshot, true)).toBe(false)
})

test('dismissing, unmounting and superseding a warning settle pending close requests', async () => {
  const gate = closeRequests()
  const first = gate.ask(hide)
  gate.answer(hide, false)
  expect(await first).toBe(false)
  const pending = gate.ask(quit)
  gate.cancel()
  expect(await pending).toBe(false)
  const busy = gate.ask(hide)
  expect(await gate.ask(null)).toBe(true)
  expect(await busy).toBe(false)
})

test('app close overrides are isolated from terminal overrides', () => {
  const profile = new TextEncoder().encode(
    JSON.stringify({
      schema_version: 1,
      overrides: [
        {
          command_id: 'dialog.app_close.confirm',
          context: 'AppCloseDialog',
          operation: 'replace',
          sequence: [['cmd', 'y']],
        },
        { command_id: 'dialog.terminal_close.dismiss', operation: 'unbind' },
      ],
    }),
  ).buffer as ArrayBuffer
  const matcher = closeMatcher(closeBindings('app', profile))
  const enter = { key: 'Enter', metaKey: false, ctrlKey: false, altKey: false, shiftKey: false }
  expect(matcher.match(enter, false, false)).toBe('prefix')
  expect(matcher.match({ ...enter, key: 'y', metaKey: true }, false, false)).toBe('confirm')
  expect(matcher.match({ ...enter, key: 'Escape' }, false, false)).toBe('dismiss')
  expect(closeMatcher(closeBindings('terminal', profile)).match(enter, false, false)).toBe(
    'confirm',
  )
})

test('window close always vetoes teardown and hides only on approval or idle', async () => {
  const gate = closeRequests()
  let hidden = 0
  const hideWindow = async () => {
    hidden++
  }
  const cancelled = handleWindowClose(gate.ask(hide), hideWindow)
  gate.answer(hide, false)
  expect(await cancelled).toBe(false)
  expect(hidden).toBe(0)
  const approved = handleWindowClose(gate.ask(hide), hideWindow)
  expect(hidden).toBe(0)
  gate.answer(hide, true)
  expect(await approved).toBe(false)
  expect(hidden).toBe(1)
  expect(await handleWindowClose(gate.ask(null), hideWindow)).toBe(false)
  expect(hidden).toBe(2)
})

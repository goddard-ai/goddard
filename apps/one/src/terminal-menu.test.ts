import { expect, test } from 'bun:test'
import { terminalMenu } from './terminal-menu'

function fixture() {
  const calls: string[] = []
  const state = { active: true, current: true, text: 'initial', bracketed: true }
  const host: Parameters<typeof terminalMenu>[2] = {
    input: {
      current: () => state.current,
      mode: (read) => read(),
      context: (read) => read(),
      insert: async (text) => {
        calls.push(text)
        return true
      },
    },
    active: () => state.active,
    clipboard: () => state.text,
    copy: async (text) => {
      calls.push('copy ' + text)
      return true
    },
    preparePaste: async () => state.bracketed,
    selectAll: async () => calls.push('select'),
    generate: () => calls.push('generate'),
    error: (message) => calls.push('error ' + message),
  }
  const body = { x: 70, y: 10, selection: 'selected' }
  return { calls, state, body, host, actions: terminalMenu(body, 'en', host)!.actions }
}

test('terminal menu keeps desktop ordering, shortcuts, separators and localized actions', async () => {
  const { actions, calls, body, host } = fixture()
  expect(actions.map((action) => action.shortcut)).toEqual(['⌘C', '⌘V', '⌘I', '⌘A'])
  expect(actions.map((action) => !!action.separatorBefore)).toEqual([false, false, true, true])
  expect(terminalMenu(body, 'ja', host)?.actions[0]?.label).toBe('コピー')
  await actions[0]!.run()
  await actions[2]!.run()
  await actions[3]!.run()
  expect(calls).toEqual(['copy selected', 'generate', 'select'])
})

test('menu requires a valid location, selection, clipboard and live session for relevant actions', () => {
  const { body, host, state } = fixture()
  expect(terminalMenu({ ...body, x: NaN }, 'en', host)).toBeNull()
  expect(terminalMenu({ ...body, selection: 1 }, 'en', host)).toBeNull()
  state.text = ''
  body.selection = ''
  const enabled = () => terminalMenu(body, 'en', host)!.actions.map((action) => !action.disabled)
  expect(enabled()).toEqual([false, false, true, true])
  host.input = null
  body.selection = 'offline'
  expect(enabled()).toEqual([true, false, false, false])
})

test('paste uses the latest clipboard and live mode, without allowing early bracket termination', async () => {
  const { actions, calls, state } = fixture()
  state.text = 'a\nb\x1b[201~'
  await actions[1]!.run()
  state.bracketed = false
  state.text = 'plain'
  await actions[1]!.run()
  state.text = ''
  await actions[1]!.run()
  expect(calls).toEqual(['\x1b[200~a\nb[201~\x1b[201~', 'plain'])
})

test('menu paste reports a rejected write once while the pane is active', async () => {
  const { actions, calls, host } = fixture()
  host.input!.insert = async () => { throw new Error('queue full') }
  await actions[1]!.run()
  expect(calls).toEqual(['error queue full'])
})

test('paste cannot follow a changed prompt or inactive pane while WebKit replies', async () => {
  for (const flag of ['current', 'active'] as const) {
    const { actions, calls, state } = fixture()
    const pending = actions[1]!.run()
    state[flag] = false
    await pending
    await actions[2]!.run()
    await actions[3]!.run()
    expect(calls).toEqual([])
  }
})

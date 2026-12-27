import { test, expect } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { codingTerminals, maintenanceScript } from './coding-terminal'
import { setups } from './coding-setup'
import { TerminalSession } from './terminal-session'

function fixture(external = false) {
  const calls: any[] = []
  const client = {
    connected: true,
    subscribe: () => () => {},
    async request(command: any) {
      calls.push(command)
      if (command.type === 'workspace')
        return { type: 'workspace', result: { type: 'directory', home: '/fixture' } }
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  return { client, calls, terminals: codingTerminals(client, external) }
}

test('agent setup selects the desktop install, sign-in and update paths', () => {
  expect(maintenanceScript('codex', false, 'setup')).toBe(setups.codex.install + ' && codex login')
  expect(maintenanceScript('codex', true, 'setup')).toBe('codex login')
  expect(maintenanceScript('codex', true, 'update')).toBe('codex update')
  expect(maintenanceScript('codex', false, 'update')).toBeNull()
  expect(maintenanceScript('deepSeek', true, 'setup')).toBeNull()
  expect(maintenanceScript('deepSeek', false, 'setup')).toBe(setups.deepSeek.install)
  expect(maintenanceScript('deepSeek', true, 'update')).toBe(setups.deepSeek.install)
})

test('external and disconnected daemons cannot launch maintenance commands', async () => {
  for (const external of [true, false]) {
    const { client, calls, terminals } = fixture(external)
    if (!external) Object.assign(client, { connected: false })
    await terminals.launch('amp', true, 'update', 'en')
    await terminals.launch('amp', false, 'setup', 'en')
    expect(calls).toEqual([])
    expect(terminals.state.runs).toEqual({})
  }
})

test('setup and update share a single local slot and reclaim without executing twice', async () => {
  const { client, calls, terminals } = fixture()
  const first = terminals.launch('codex', true, 'update', 'en')
  await terminals.launch('codex', true, 'setup', 'en')
  await first
  const run = terminals.state.runs.codex!
  expect(run.focus).toBe(2)
  expect(run.command).toMatchObject({
    script: 'codex update',
    name: 'Update Codex CLI',
    icon: 'download',
    close_on_success: true,
  })
  const attach = () =>
    new TerminalSession(
      client,
      run.id,
      undefined,
      run.cwd!,
      { output() {}, exit() {}, error() {} },
      run.started,
      run.command,
    )
  const view = attach()
  await view.open(80, 20)
  run.started = true
  terminals.dismissUnstarted()
  expect(terminals.current('codex', run.id)).toBeDefined()
  view.detach()
  const restored = attach()
  await restored.open(90, 25)
  expect(calls.map((c) => c.type)).toEqual(['workspace', 'openCommandTerminal', 'resizeTerminal'])
  expect(calls[1]).toMatchObject({ cwd: '/fixture', command: run.command })
  expect(calls[1].owner).toBeUndefined()
  await restored.close()
})

test('failed sign-in retains output and refreshes detection, success and exit refresh only once', async () => {
  const { terminals: t } = fixture()
  await t.launch('amp', false, 'setup', 'en')
  const id = t.state.runs.amp!.id
  t.event('amp', id, { type: 'end', code: 0 })
  expect(t.state.checks.amp).toBeUndefined()
  t.event('amp', id, { type: 'command-exit', code: 1 })
  expect(t.current('amp', id)?.shell?.lastExit).toBe(1)
  expect(t.state.checks.amp).toBe(1)
  t.event('amp', id, { type: 'begin' })
  t.event('amp', id, { type: 'end', code: 0 })
  t.close('amp', id, true)
  expect(t.current('amp', id)).toBeUndefined()
  expect(t.state.checks.amp).toBe(2)
})

test('dismissal invalidates pending home lookup and late exits cannot close a new run', async () => {
  const { terminals: t } = fixture()
  const pending = t.launch('claude', false, 'setup', 'en')
  const old = t.state.runs.claude!.id
  t.dismissUnstarted()
  await pending
  expect(t.state.runs.claude).toBeUndefined()
  await t.launch('claude', true, 'update', 'en')
  t.event('claude', old, { type: 'command-exit', code: 0 })
  t.close('claude', old, true)
  expect(t.state.runs.claude?.action).toBe('update')
  expect(t.state.checks.claude).toBeUndefined()
})

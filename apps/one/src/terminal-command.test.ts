import { expect, test } from 'bun:test'
import type { AgentSession, WakuClient } from '@waku/client'
import { createTerminalCommand, terminalCommandKey } from './terminal-command'

function fixture() {
  const calls: any[] = []
  const input: string[] = []
  const state = {
    active: true,
    mode: 'plain',
    command: 'git status',
    closed: false,
    installed: true,
  }
  const client = {
    connected: true,
    async request(payload: any) {
      calls.push(payload)
      switch (payload.type) {
        case 'getSettings':
          return {
            type: 'settings',
            settings: { provider_binary_overrides: { codex: '/bin/agent' } },
          }
        case 'probeProvider':
          return {
            type: 'providerProbe',
            probe: { installed: state.installed, path: '/bin/agent' },
          }
        case 'workspace':
          return { type: 'workspace', result: { type: 'terminalCommand', command: state.command } }
      }
    },
  } as unknown as WakuClient
  const bar = createTerminalCommand(
    {
      task: { provider: 'codex', model: 'chosen', reasoning_effort: 'low' } as AgentSession,
      client,
      cwd: '/remote/repo',
      shell: '/bin/zsh',
      current: () => state.active,
      context: async () => 'recent output',
      mode: async () => state.mode,
      insert: (data) => input.push(data),
      close: () => {
        state.closed = true
      },
    },
    'en',
  )
  bar.state.text = '  show changes  '
  return { state, calls, input, bar }
}

test('both Enter chords generate once, then require a separate review action', async () => {
  for (const run of [false, true]) {
    const { calls, input, bar, state } = fixture()
    await Promise.all([bar.confirm(run), bar.confirm(run)])
    expect(calls).toHaveLength(3)
    expect(calls[1].binaryOverride).toBe('/bin/agent')
    expect(calls[2].operation).toEqual({
      type: 'generateTerminalCommand',
      cwd: '/remote/repo',
      shell: 'zsh',
      request: 'show changes',
      scrollback: 'recent output',
      invocation: {
        binary: '/bin/agent',
        provider: 'codex',
        model: 'chosen',
        reasoning_effort: 'low',
      },
    })
    expect(input).toEqual([])
    expect(bar.state).toMatchObject({ phase: 'review', provider: 'Codex CLI', text: 'git status' })
    bar.state.text = 'git diff'
    await Promise.all([bar.confirm(run), bar.confirm(run)])
    expect(input).toEqual([run ? 'git diff\r' : 'git diff'])
    expect(state.closed).toBeTrue()
  }
})

test('multiline commands require live bracketed paste and cannot end the paste themselves', async () => {
  const { state, input, bar } = fixture()
  state.mode = 'bracketed'
  state.command = 'one\r\ntwo'
  await bar.confirm(false)
  state.mode = 'plain'
  await bar.confirm(true)
  expect(bar.state.error).toContain('multiple')
  state.mode = 'bracketed'
  bar.state.text = 'one\x1b[201~\ntwo'
  await bar.confirm(true)
  expect(input).toEqual([])
  bar.state.text = 'one\ntwo'
  await bar.confirm(true)
  expect(input).toEqual(['\x1b[200~one\ntwo\x1b[201~\r'])
})

test('dismissal, changing terminal and unavailable provider never write a command', async () => {
  const { state, input, bar, calls } = fixture()
  state.installed = false
  await bar.confirm(false)
  expect(bar.state.phase).toBe('describe')
  expect(bar.state.text).toBe('  show changes  ')
  expect(bar.state.error).toContain('No agent')
  state.installed = true
  const pending = bar.confirm(true)
  bar.dismiss()
  await pending
  expect(calls.some((call) => call.type === 'workspace')).toBeFalse()
  expect(input).toEqual([])
  const next = fixture()
  await next.bar.confirm(false)
  const write = next.bar.confirm(true)
  next.state.active = false
  await write
  expect(next.input).toEqual([])
})

test('terminal command editor respects composition and multiline entry', () => {
  const event = { key: 'Enter', shiftKey: false, metaKey: false, altKey: false, ctrlKey: false }
  expect(terminalCommandKey(event, true)).toBeNull()
  expect(terminalCommandKey({ ...event, shiftKey: true }, false)).toBeNull()
  expect(terminalCommandKey(event, false)).toBe('confirm')
  expect(terminalCommandKey({ ...event, metaKey: true }, false)).toBe('run')
  expect(terminalCommandKey({ ...event, key: 'Escape' }, false)).toBe('dismiss')
})

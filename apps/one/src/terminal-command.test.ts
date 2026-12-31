import { expect, test } from 'bun:test'
import type { AgentSession, WakuClient } from '@waku/client'
import { createTerminalCommand, recoverTerminalCommand, type TerminalCommandReviews } from './terminal-command'
import { terminalCommandShortcuts } from './terminal-command-shortcuts'

function fixture() {
  const reviews: TerminalCommandReviews = new Map()
  const calls: any[] = []
  const input: string[] = []
  const state = {
    active: true,
    mode: 'plain',
    directory: '/remote/repo',
    output: 'recent output',
    onSettings: () => {},
    command: 'git status',
    closed: false,
    delivery: async () => true,
    installed: true,
    task: {
      id: 'task',
      provider: 'codex',
      model: 'chosen',
      reasoning_effort: 'low',
    } as AgentSession,
    models: [] as { id: string; is_default?: boolean }[],
    discover: () => {},
    readContext: () => {},
    afterGenerate: () => {},
  }
  const client = {
    connected: true,
    async request(payload: any) {
      calls.push(payload)
      switch (payload.type) {
        case 'getSettings':
          state.onSettings()
          return {
            type: 'settings',
            settings: { provider_binary_overrides: { codex: '/bin/agent' } },
          }
        case 'probeProvider':
          if (payload.discoverModels) state.discover()
          return {
            type: 'providerProbe',
            probe: { installed: state.installed, path: '/bin/agent', models: state.models },
          }
        case 'workspace':
          state.afterGenerate()
          return { type: 'workspace', result: { type: 'terminalCommand', command: state.command } }
      }
    },
  } as unknown as WakuClient
  const bar = createTerminalCommand(
    {
      recovery: { reviews, id: 'pane' },
      task: () => state.task,
      client,
      get cwd() {
        return state.directory
      },
      shell: '/bin/zsh',
      current: () => state.active,
      context: async () => {
        state.readContext()
        return state.output
      },
      mode: async () => state.mode,
      insert: (data) => {
        input.push(data)
        return state.delivery()
      },
      close: () => {
        state.closed = true
      },
    },
    'en',
  )
  bar.state.text = '  show changes  '
  return { state, calls, input, bar, reviews }
}

test('remounting after a lost reply restores only the reviewed text and cannot repeat the command', async () => {
  const { state, bar, reviews, input } = fixture()
  const ack = Promise.withResolvers<boolean>()
  state.delivery = () => ack.promise
  await bar.confirm(false)
  expect(reviews.size).toBe(0)
  bar.state.text = 'printf edited'
  const sending = bar.confirm(true)
  await Promise.resolve()
  bar.dispose()
  expect(reviews.get('pane')).toEqual({ text: 'printf edited' })
  let closed = false
  expect(recoverTerminalCommand(reviews, 'other', 'en', () => {})).toBeNull()
  const restored = recoverTerminalCommand(reviews, 'pane', 'en', () => { closed = true })!
  ack.reject(new Error('lost reply'))
  await sending
  expect(restored.state).toMatchObject({ text: 'printf edited', phase: 'unconfirmed' })
  expect(restored.state.error).toContain('Check the terminal')
  await restored.confirm(true)
  await restored.confirm(false)
  expect(input).toEqual(['printf edited\r'])
  expect(closed).toBe(false)
  restored.dismiss()
  expect(closed).toBe(true)
  expect(reviews.size).toBe(0)
})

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

test('an unconfirmed command stays available for copying without repeating the write', async () => {
  for (const run of [false, true]) {
    const { state, bar, input } = fixture()
    const ack = Promise.withResolvers<boolean>()
    state.delivery = () => ack.promise
    await bar.confirm(false)
    bar.state.text = 'git diff'
    const pending = bar.confirm(run)
    await Promise.resolve()
    expect(bar.state.phase).toBe('sending')
    expect(state.closed).toBe(false)
    await bar.confirm(true)
    if (run) ack.reject(new Error('timed out'))
    else ack.resolve(false)
    await pending
    await bar.confirm(false)
    await bar.confirm(true)
    expect(input).toEqual([run ? 'git diff\r' : 'git diff'])
    expect(bar.state).toMatchObject({ phase: 'unconfirmed', text: 'git diff' })
    expect(bar.state.error).toContain('Check the terminal')
    expect(state.closed).toBe(false)
    bar.dismiss()
    expect(state.closed).toBe(true)
  }
})

test('a late acknowledgement cannot dismiss a replacement command bar', async () => {
  const { state, bar, reviews } = fixture()
  const ack = Promise.withResolvers<boolean>()
  state.delivery = () => ack.promise
  await bar.confirm(false)
  const pending = bar.confirm(true)
  await Promise.resolve()
  expect(bar.state.phase).toBe('sending')
  bar.dispose()
  const replacement = { text: 'another command' }
  reviews.set('pane', replacement)
  ack.resolve(true)
  await pending
  expect(state.closed).toBe(false)
  expect(reviews.get('pane')).toBe(replacement)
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
  const keys = terminalCommandShortcuts()
  expect(keys.match(event, true)).toBeNull()
  expect(keys.match({ ...event, shiftKey: true }, false)).toBeNull()
  expect(keys.match(event, false)).toBe('confirm')
  expect(keys.match({ ...event, metaKey: true }, false)).toBe('run')
  expect(keys.match({ ...event, key: 'Escape' }, false)).toBe('dismiss')
})

test('Enter uses the current task configuration even if the bar opened before the model changed', async () => {
  const { state, bar, calls, input } = fixture()
  state.task = { ...state.task, provider: 'cursor', model: 'picked', reasoning_effort: 'high' }
  await bar.confirm(true)
  expect(calls[1]).toMatchObject({
    provider: 'cursor',
    discoverModels: false,
    binaryOverride: null,
  })
  expect(calls[2].operation.invocation).toMatchObject({
    provider: 'cursor',
    model: 'picked',
    reasoning_effort: 'high',
  })
  expect(bar.state).toMatchObject({ phase: 'review', provider: 'Cursor CLI' })
  expect(input).toEqual([])
})

test('an unselected terminal model follows its own daemon catalog, including fallback', async () => {
  for (const mode of ['default', 'first', 'missing', 'unavailable']) {
    const { state, calls, bar, input } = fixture()
    state.task = { ...state.task, provider: 'cursor', model: null }
    state.models =
      mode === 'missing'
        ? []
        : [{ id: 'first' }, { id: 'preferred', is_default: mode === 'default' }]
    if (mode === 'unavailable')
      state.discover = () => {
        throw new Error('No catalog')
      }
    await bar.confirm(false)
    const invocation = calls.find((call) => call.type === 'workspace').operation.invocation
    expect(invocation.model).toBe(
      mode === 'default' ? 'preferred' : mode === 'first' ? 'first' : null,
    )
    expect(bar.state.phase).toBe('review')
    expect(input).toEqual([])
  }
})

test('terminal generation skips model discovery for daemon-pinned providers', async () => {
  for (const provider of ['codex', 'claude'] as const) {
    const { state, calls, bar } = fixture()
    state.task = { ...state.task, provider, model: null }
    await bar.confirm(false)
    expect(calls.some((call) => call.discoverModels)).toBe(false)
    expect(calls[2].operation.invocation).toMatchObject({ provider, model: null })
  }
})

test('changes during discovery, context capture or generation leave the request available for retry', async () => {
  for (const phase of ['discover', 'readContext', 'afterGenerate'] as const) {
    const { state, bar, calls, input } = fixture()
    state.task = { ...state.task, provider: 'cursor', model: null }
    state[phase] = () => {
      if (phase === 'discover') state.task.provider = 'claude'
      if (phase === 'readContext') state.task.reasoning_effort = 'high'
      if (phase === 'afterGenerate') state.task.model = 'updated'
    }
    await bar.confirm(true)
    expect(calls.filter((call) => call.type === 'workspace')).toHaveLength(
      phase === 'afterGenerate' ? 1 : 0,
    )
    expect(bar.state.phase).toBe('describe')
    expect(bar.state.text).toBe('  show changes  ')
    expect(bar.state.error).toContain('changed')
    state[phase] = () => {}
    await bar.confirm(true)
    expect(bar.state.phase).toBe('review')
    expect(input).toEqual([])
  }
})

test('a live multiline hint cannot authorize insertion and clears a resolved paste warning', async () => {
  const { state, input, bar } = fixture()
  state.command = 'one\ntwo'
  bar.updateHint(true)
  await bar.confirm(true)
  expect(bar.state.bracketed).toBeTrue()
  expect(bar.state.phase).toBe('review')
  expect(input).toEqual([])
  await bar.confirm(true)
  expect(bar.state.error).toContain('multiple')
  expect(bar.state.bracketed).toBeFalse()
  expect(input).toEqual([])
  bar.updateHint(true)
  expect(bar.state.error).toBe('')
  state.mode = 'alternate'
  await bar.confirm(true)
  expect(input).toEqual([])
  const error = bar.state.error
  bar.updateHint(false)
  expect(bar.state.error).toBe(error)
  state.mode = 'bracketed'
  await bar.confirm(false)
  expect(input).toEqual(['\x1b[200~one\ntwo\x1b[201~'])
  bar.updateHint(false)
  expect(bar.state.bracketed).toBeTrue()
})

test('generation captures the directory and terminal output at Enter before provider lookup', async () => {
  const { state, calls, input, bar } = fixture()
  state.directory = '/remote/other'
  state.output = 'build failed'
  state.onSettings = () => {
    state.output = 'unrelated later output'
  }
  await bar.confirm(false)
  expect(calls.find((call) => call.type === 'workspace').operation).toMatchObject({
    cwd: '/remote/other',
    scrollback: 'build failed',
  })
  expect(bar.state.phase).toBe('review')
  state.directory = '/remote/repo'
  await bar.confirm(true)
  expect(input).toEqual([])
  expect(bar.state.error).toContain('terminal changed')
})

test('a directory change during lookup cancels generation and retry takes a fresh snapshot', async () => {
  const { state, calls, input, bar } = fixture()
  state.onSettings = () => {
    state.directory = '/remote/new'
  }
  await bar.confirm(true)
  expect(calls.map((call) => call.type)).toEqual(['getSettings'])
  expect(bar.state.phase).toBe('describe')
  expect(bar.state.text).toBe('  show changes  ')
  state.output = '   '
  await bar.confirm(true)
  expect(calls.find((call) => call.type === 'workspace').operation).toMatchObject({
    cwd: '/remote/new',
    scrollback: null,
  })
  expect(input).toEqual([])
})

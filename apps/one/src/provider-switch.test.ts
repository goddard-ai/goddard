import { expect, test } from 'bun:test'
import type { AgentSession, Command, WakuClient } from '@waku/client'
import { newTask } from './new-task'
import { handoffItems, handoffEvaluation, handoffEnvelope } from './provider-handoff'
import { proposeSwitch, switchProvider } from './provider-switch'
import { resolveFavorite } from './model-favorites'

function fixture() {
  const task = {
    ...newTask('project'),
    history_generation: 3,
    provider_session_id: 'old',
    turns: [
      { id: 'first', turn_count: 1 },
      { id: 'second', turn_count: 2 },
    ],
    messages: [
      { turn_id: 'first', role: 'user', content: 'first prompt' },
      { turn_id: 'first', role: 'assistant', content: 'prior reply' },
      { turn_id: 'second', role: 'user', content: 'internal', display_content: 'continue' },
      { turn_id: 'second', role: 'system', hidden: true, content: 'private nudge' },
      { turn_id: 'second', role: 'assistant', content: 'recent reply' },
    ],
    transcript_blocks: [
      {
        after_message: 2,
        turn_id: 'first',
        content: {
          kind: 'activities',
          data: [
            { title: 'Tool', detail: 'detail', output: 'result' },
            { title: 'Thinking', reasoning: { text: 'private reasoning' } },
          ],
        },
      },
    ],
  } as unknown as AgentSession
  const destination: AgentSession = {
    ...task,
    provider: 'claude',
    model: 'alpha',
    reasoning_effort: 'high',
    service_tier: 'fast',
  }
  const state = {
    cli: true,
    resume: true,
    ready: true,
    valid: true,
    staleAt: '',
    source: task,
    answers: {} as Record<string, unknown>,
    loseAck: false,
  }
  const calls: { command: Command; session?: string; runtime?: string }[] = []
  const client = {
    connected: true,
    get agentCliAvailable() {
      return state.cli
    },
    async request(command: Command, session?: string, runtime?: string) {
      calls.push({ command, session, runtime })
      if (state.staleAt === command.type) state.valid = false
      switch (command.type) {
        case 'getSettings':
          return {
            type: 'settings',
            settings: {
              disabled_providers: [],
              eval: state.ready ? { provider: 'typeSafe' } : null,
              inference: { typeSafe: { credentialConfigured: true } },
            },
          }
        case 'probeProvider':
          return {
            type: 'providerProbe',
            probe: { provider: 'claude', installed: true, models: [] },
          }
        case 'hydrateSession':
          return { type: 'session', session: state.source }
        case 'loadProviderSession':
          if (!state.resume) throw new Error('missing')
          return { type: 'providerSessionHistory' }
        case 'indexSession':
          throw new Error('offline index')
        case 'evaluate':
          return { type: 'evaluation', evaluation: { answers: state.answers } }
        case 'switchSessionProvider':
          if (state.loseAck) throw new Error('offline')
          return { type: 'session', session: destination }
        default:
          throw new Error(command.type)
      }
    },
  } as unknown as WakuClient
  const owner = {
    task,
    client,
    cwd: '/repo',
    current: () => state.valid,
    draft: false,
    observe: async () => {},
    notify: () => {},
  }
  function suspend() {
    task.suspended_provider_sessions = [
      {
        provider: 'claude',
        cursor: { provider: 'claude', sessionId: 'prior' },
        boundary: { messages: 2, blocks: 1 },
      },
    ]
  }
  function proposal() {
    return proposeSwitch(owner, task, destination, !state.ready)
  }
  function request() {
    const command = calls.find((row) => row.command.type === 'switchSessionProvider')?.command
    if (command?.type !== 'switchSessionProvider') throw new Error('missing switch')
    return command.request
  }
  return { task, state, client, destination, calls, proposal, suspend, request }
}

test('picking a different provider with a handoff owner prepares a warning without mutating the session', async () => {
  const f = fixture()
  const result = await resolveFavorite(
    f.client,
    f.task,
    false,
    { provider: 'claude', model: 'alpha' },
    new Map(),
    () => true,
    false,
    true,
  )
  expect(result?.switching).toBe(true)
  expect(result?.missing).toBe(false)
  expect(f.proposal().turns).toBe(2)
  expect(f.calls.map((c) => c.command.type)).toEqual([
    'getSettings',
    'probeProvider',
    'hydrateSession',
  ])
  expect(f.task.provider).toBe('codex')
})

test('a short handoff keeps visible messages and bounded tools in transcript order without evaluation', async () => {
  const f = fixture()
  expect(handoffItems(f.task).map((item) => item.id)).toEqual(['m0', 'm1', 'b0.0', 'm2', 'm4'])
  expect(await switchProvider(f.proposal())).toBe(f.destination)
  const request = f.request()
  expect(request).toMatchObject({
    source: 'codex',
    historyGeneration: 3,
    boundary: { messages: 5, blocks: 1 },
    resumeCursor: null,
    configuration: {
      provider: 'claude',
      options: { model: 'alpha', reasoningEffort: 'high', serviceTier: 'fast' },
    },
  })
  expect(request.handoff).toContain('kind="full"')
  expect(request.handoff).toContain('Tool\n    detail\n    result\n\nUser: continue')
  expect(request.handoff).not.toContain('private')
  expect(request.handoff).not.toContain('internal')
  expect(f.calls.map((row) => row.command.type)).toEqual([
    'hydrateSession',
    'getSettings',
    'indexSession',
    'switchSessionProvider',
  ])
  expect(f.calls.at(-1)?.session).toBe(f.task.id)
})

test('a valid suspended cursor resumes only the missing turns and uses absolute item IDs', async () => {
  const f = fixture()
  f.suspend()
  f.state.answers = { m4: { type: 'noul', noul: 0.2 } }
  expect(f.proposal().turns).toBe(1)
  await switchProvider(f.proposal())
  const evaluation = f.calls.find((row) => row.command.type === 'evaluate')
  expect(evaluation?.command).toMatchObject({
    feature: 'provider-switch',
    timeoutSecs: 180,
    questions: { m4: { type: 'noul' } },
  })
  expect(evaluation?.runtime).toBe(f.task.id)
  expect(f.request().resumeCursor).toEqual({ provider: 'claude', sessionId: 'prior' })
  expect(f.request().handoff).toContain('kind="delta"')
  expect(f.request().handoff).toContain('User: continue')
  expect(f.request().handoff).not.toContain('recent reply')
  expect(f.request().handoff).not.toContain('first prompt')
})

test('missing provider history restarts with the complete handoff', async () => {
  const f = fixture()
  f.suspend()
  f.state.resume = false
  await switchProvider(f.proposal())
  expect(f.request().resumeCursor).toBeNull()
  expect(f.request().handoff).toContain('first prompt')
})

test('thin evaluations use an index when the CLI is available and verbatim text otherwise', async () => {
  for (const cli of [true, false]) {
    const f = fixture()
    f.suspend()
    f.state.cli = cli
    await switchProvider(f.proposal())
    const text = f.request().handoff
    if (cli) {
      expect(text).toContain('kind="index" turns="2"')
      expect(text).toContain('goddard-agent read --turn N')
      expect(text).not.toContain('recent reply')
    } else {
      expect(text).toContain('recent reply')
      expect(text).not.toContain('goddard-agent read')
    }
  }
})

test('large indexes bound scoring bytes and cap scored excerpts but retain every user message', () => {
  const items = [
    { id: 'm0', always: true, text: 'User: first', turn: 1 },
    ...Array.from({ length: 900 }, (_, i) => ({
      id: 'm' + (i + 1),
      always: false,
      text: 'line ' + i + '界'.repeat(270),
      turn: 1,
    })),
    { id: 'm901', always: true, text: 'User: last', turn: 1 },
  ]
  const evaluation = handoffEvaluation(items, true)!
  expect(new TextEncoder().encode(JSON.stringify(evaluation)).length).toBeLessThanOrEqual(
    256 * 1024,
  )
  expect(evaluation.questions['m1.0']).toBeUndefined()
  expect(evaluation.questions['m900.0']).toBeDefined()
  const answers = Object.fromEntries(
    Object.keys(evaluation.questions).map((id) => [id, { type: 'noul', noul: 0.5 }]),
  )
  const body = handoffEnvelope(items, 'codex', false, true, answers)
  expect(body.match(/— line/g)).toHaveLength(6)
  expect(body).toContain('User: first')
  expect(body).toContain('User: last')
  expect(
    handoffEvaluation([{ id: 'm0', text: 'x'.repeat(300000), always: true }, items[1]!], false),
  ).toBeUndefined()
})

test('navigation, changes to the transcript and busy sessions stop the switch', async () => {
  for (const step of [
    'hydrateSession',
    'getSettings',
    'loadProviderSession',
    'indexSession',
    'evaluate',
  ]) {
    const f = fixture()
    f.suspend()
    f.state.staleAt = step
    await expect(switchProvider(f.proposal())).rejects.toThrow('selected task changed')
    expect(f.calls.some((row) => row.command.type === 'switchSessionProvider')).toBe(false)
  }
  const f = fixture()
  for (const change of [
    { history_generation: 4 },
    { messages: [] },
    { status: 'working' as const },
    { provider: 'claude' as const },
  ]) {
    f.state.source = { ...f.task, ...change }
    await expect(switchProvider(f.proposal())).rejects.toThrow('task changed')
  }
  expect(f.calls.some((row) => row.command.type === 'switchSessionProvider')).toBe(false)
})

test('concurrent switches and lost acknowledgements never replay a provider change', async () => {
  const f = fixture()
  f.state.loseAck = true
  const first = switchProvider(f.proposal())
  await expect(switchProvider(f.proposal())).rejects.toThrow('unavailable')
  await expect(first).rejects.toThrow('offline')
  expect(f.calls.filter((row) => row.command.type === 'switchSessionProvider')).toHaveLength(1)
})

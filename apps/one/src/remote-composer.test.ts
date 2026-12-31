import { existingCheckoutReply } from './existing-checkout.fixture'
import { continuePrompt } from './continue-turn'
import { prepareComposerSubmission } from './composer-submission'
import { prepareAnnotationSubmission } from './annotation-submission'
import { createFollowUpStore } from './follow-up-store'
import { expect, test } from 'bun:test'
import type { AgentSession, WakuClient } from '@waku/client'
import { remoteComposerActions, remoteDraftStore } from './remote-composer'

const task = {
  id: 'same',
  project_id: 'project',
  provider: 'codex',
  runtime_mode: 'full-access',
  status: 'idle',
  turns: [],
  messages: [],
  workspace: { kind: 'worktree', path: '/remote' },
} as unknown as AgentSession

test('the original remote draft survives navigation without following a repointed host', async () => {
  const identity = {}
  const store = remoteDraftStore(identity)
  store.setClient({
    request: async () => ({
      type: 'settings',
      settings: { composer_drafts_experiment_enabled: false },
    }),
  } as unknown as WakuClient)
  await store.load()
  store.edit(task, 'private')
  store.setClient(null)
  expect(remoteDraftStore(identity).drafts.same?.draft.text).toBe('private')
  expect(remoteDraftStore({}).drafts.same).toBeUndefined()
})

test('remote Continue stays hidden and cannot become a follow-up when another client resumes', async () => {
  const selected = {
    ...task,
    turns: [{ id: 'turn', provider_turn_started: true, status: 'failed' }],
  } as AgentSession
  let current = selected
  const sent: unknown[] = []
  const client = {
    connected: true,
    async request(command: { type: string }) {
      const checkout = existingCheckoutReply(command)
      if (checkout) return checkout
      if (command.type === 'hydrateSession') return { type: 'session', session: current }
      if (command.type === 'loadTaskState')
        return { type: 'taskState', projects: [{ id: 'project', path: '/remote' }] }
      if (command.type === 'attachSession') return { type: 'sessionRuntime', runtimeId: 'runtime' }
      if (command.type === 'promptWithConfiguration') sent.push(command)
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const actions = remoteComposerActions(client, () => true, async () => {}, () => {}, async () => [])
  const resume = () => actions.send(selected, continuePrompt, [], false, undefined, 'continue')
  await resume()
  expect(sent).toHaveLength(1)
  expect(sent[0]).toMatchObject({ prompt: continuePrompt, hidden: true })
  current = { ...selected, status: 'working' }
  await expect(resume()).rejects.toThrow('already resumed')
  expect(sent).toHaveLength(1)
})

test('remote Continue retries an unstarted prompt in its original host context', async () => {
  const selected = {
    ...task,
    turns: [{ id: 'first', provider_turn_started: false, status: 'failed' }],
    messages: [{ id: 'before', role: 'user', turn_id: 'first', content: '/review original' }],
  } as AgentSession
  const sent: unknown[] = []
  const client = {
    connected: true,
    async request(command: { type: string }, sessionId?: string, runtimeId?: string) {
      const checkout = existingCheckoutReply(command)
      if (checkout) return checkout
      if (command.type === 'hydrateSession') return { type: 'session', session: selected }
      if (command.type === 'loadTaskState')
        return { type: 'taskState', projects: [{ id: 'project', path: '/remote' }] }
      if (command.type === 'attachSession') return { type: 'sessionRuntime', runtimeId: 'remote' }
      if (command.type === 'promptWithConfiguration') sent.push({ command, sessionId, runtimeId })
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const actions = remoteComposerActions(client, () => true, async () => {}, () => {}, async () => [])
  await actions.send(selected, continuePrompt, [], false, undefined, 'continue')
  expect(sent).toHaveLength(1)
  expect(sent[0]).toMatchObject({
    command: { prompt: '/review original', hidden: false },
    sessionId: selected.id,
    runtimeId: 'remote',
  })
})

test('prompt and cancellation use the selected runtime and stop after a host switch', async () => {
  const calls: string[] = []
  let current = true
  let switchAt = ''
  const client = {
    connected: true,
    async request(command: { type: string }, sessionId?: string, runtimeId?: string) {
      const checkout = existingCheckoutReply(command)
      if (checkout) return checkout
      calls.push(command.type)
      if (command.type === switchAt) current = false
      if (command.type === 'hydrateSession') return { type: 'session', session: task }
      if (command.type === 'loadTaskState')
        return { type: 'taskState', projects: [{ id: 'project', path: '/remote' }] }
      if (command.type === 'attachSession') return { type: 'sessionRuntime', runtimeId: 'runtime' }
      if (command.type === 'workspace') return { type: 'workspace', result: { type: 'ack' } }
      expect([sessionId, runtimeId]).toEqual(['same', 'runtime'])
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const actions = remoteComposerActions(
    client,
    () => current,
    async () => {
      calls.push('observe')
    },
    () => {},
    async () => [],
  )
  await actions.send(task, 'hello', [], false)
  expect(calls.slice(-2)).toEqual(['observe', 'promptWithConfiguration'])
  await actions.stop(task)
  expect(calls.slice(-2)).toEqual(['cancel', 'cancelComputerUse'])
  calls.length = 0
  switchAt = 'attachSession'
  await expect(actions.stop(task)).rejects.toThrow('connection changed')
  expect(calls).not.toContain('cancel')
  expect(calls).not.toContain('cancelComputerUse')
  current = true
  await expect(actions.send(task, 'hello', [], false)).rejects.toThrow('connection changed')
  expect(calls).not.toContain('promptWithConfiguration')
})

function annotated(text: string) {
  return prepareAnnotationSubmission(
    [
      {
        id: 1,
        message_id: 'm',
        spans: [{ row: 'r', index: 0, start: 0, end: 5, text: 'quote', block_break: false }],
        comment: 'note',
      },
    ],
    text,
  )
}

test('remote direct and queued command and annotation delivery preserves separate provider and visible text', async () => {
  const annotations = annotated('fix')
  const calls: any[] = []
  let working = false
  const client = {
    connected: true,
    async request(command: any) {
      const checkout = existingCheckoutReply(command)
      if (checkout) return checkout
      calls.push(command)
      if (command.type === 'getSettings') return { type: 'settings', settings: {} }
      if (command.operation?.type === 'discoverSlashCommands') {
        expect(command.operation.project_root).toBe('/remote')
        return {
          type: 'workspace',
          result: {
            type: 'slashCommands',
            commands: [
              { name: 'deploy', scope: 'Skill' },
              { name: 'review', scope: 'Project', template: 'Inspect $1' },
            ],
          },
        }
      }
      if (command.type === 'hydrateSession')
        return { type: 'session', session: working ? { ...task, status: 'working' } : task }
      if (command.type === 'loadTaskState')
        return { type: 'taskState', projects: [{ id: 'project', path: '/repo' }] }
      if (command.type === 'attachSession') return { type: 'sessionRuntime', runtimeId: 'runtime' }
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const queue = createFollowUpStore(
    () => {},
    async () => {},
    async () => {},
    'remote',
  )
  queue.setClient(client)
  const actions = remoteComposerActions(
    client,
    () => true,
    async () => {},
    () => {},
    async () => [],
    queue,
  )
  await actions.send(task, 'fix', [], false, annotations)
  const prompt = annotations.providerPrefix + 'fix'
  expect(calls.find((c) => c.type === 'promptWithConfiguration')).toMatchObject({
    prompt,
    presentation: { displayContent: annotations.bubble },
  })
  working = true
  const queued = await actions.send(task, 'fix', [], false, annotations)
  const saved = calls.find((c) => c.type === 'setDesktopQueuedPrompt')
  expect(queued).toBe(saved.queuedMessageId)
  expect(saved.message).toMatchObject({
    content: prompt,
    display_content: annotations.bubble,
  })
  calls.length = 0
  await actions.send(task, '/deploy now', [], false)
  expect(calls.find((c) => c.type === 'setDesktopQueuedPrompt').message).toMatchObject({
    content: '$deploy now',
    display_content: '/deploy now',
  })
  working = false
  await actions.send(task, '/review changes', [], false)
  expect(calls.find((c) => c.type === 'promptWithConfiguration')).toMatchObject({
    prompt: 'Inspect changes',
    presentation: { displayContent: '/review changes' },
  })
  const payload = 'remote log\n'.repeat(20).trim()
  const text = 'review ' + payload
  const paste = prepareComposerSubmission(text, [], [{ start: 7, end: text.length, revision: 'local' }])
  const atoms = [{ label: 'Pasted text (20 lines)', payload }]
  const bubble = 'review \uFFF9Pasted text (20 lines)\uFFFA'
  calls.length = 0
  await actions.send(task, paste.text, [], false, paste.annotations)
  expect(calls.find(c => c.type === 'promptWithConfiguration')).toMatchObject({
    prompt: text, presentation: { content: text, displayContent: bubble, atoms },
  })
  working = true
  await actions.send(task, paste.text, [], false, paste.annotations)
  const savedPaste = calls.find(c => c.type === 'setDesktopQueuedPrompt').message
  expect(JSON.parse(JSON.stringify(savedPaste))).toMatchObject({
    content: text, display_content: bubble, atoms,
  })
  queue.setClient(null)
})

test('remote queueing checks ownership and provider settings before resolving annotations', async () => {
  for (const change of [
    { workspace: { kind: 'worktree', path: '/remote', adoptedBy: 'next' } },
    { workspace: { kind: 'worktree', path: '/other' } },
    { workspace: { kind: 'worktree', path: '/remote', branch: 'changed' } },
    { workspace: { kind: 'local' } },
    { history_generation: 2 },
    { provider: 'claude' },
  ]) {
    const calls: string[] = []
    const client = {
      connected: true,
      async request(command: { type: string }) {
        calls.push(command.type)
        return { type: 'session', session: { ...task, status: 'working', ...change } }
      },
    } as unknown as WakuClient
    const actions = remoteComposerActions(
      client,
      () => true,
      async () => {},
      () => {},
      async () => [],
    )
    await expect(actions.send(task, '/review', [], false, annotated('/review'))).rejects.toThrow(
      /workspace|settings changed|history changed/,
    )
    expect(calls).toEqual(['hydrateSession'])
  }
})

test('a checkout move during command discovery blocks both remote follow-ups and steers', async () => {
  for (const steer of [false, true]) {
    const calls: string[] = []
    let moved = false
    const client = {
      connected: true,
      async request(command: any) {
        calls.push(command.type)
        if (command.type === 'getSettings') return { type: 'settings', settings: {} }
        if (command.type === 'hydrateSession')
          return {
            type: 'session',
            session: {
              ...task, status: 'working',
              workspace: moved ? { kind: 'worktree', path: '/other' } : task.workspace,
            },
          }
        if (command.operation?.type === 'discoverSlashCommands') {
          moved = true
          return { type: 'workspace', result: { type: 'slashCommands', commands: [] } }
        }
        throw new Error(command.type)
      },
    } as unknown as WakuClient
    const queue = {
      enqueue: async () => calls.push('queue'),
      enqueueSteer: async () => calls.push('steer'),
    } as unknown as ReturnType<typeof createFollowUpStore>
    const actions = remoteComposerActions(client, () => true, async () => {}, () => {}, async () => [], queue)
    await expect(actions.send(task, '/review', [], steer)).rejects.toThrow('workspace changed')
    expect(calls).toEqual(['hydrateSession', 'getSettings', 'workspace', 'hydrateSession'])
  }
})

test('remote composer waits for recovery and rechecks its fence after hydration', async () => {
  const calls: string[] = []
  let allowed = false
  const client = {
    connected: true,
    async request(command: { type: string }) {
      calls.push(command.type)
      if (command.type === 'hydrateSession') {
        allowed = false
        return { type: 'session', session: task }
      }
      throw new Error('Unexpected request')
    },
  } as unknown as WakuClient
  const queue = { allowsComposerSend: () => allowed } as unknown as ReturnType<
    typeof createFollowUpStore
  >
  const actions = remoteComposerActions(
    client,
    () => true,
    async () => {},
    () => {},
    async () => [],
    queue,
    true,
  )
  await expect(actions.send(task, 'hello', [], false)).rejects.toThrow('remote task recovery')
  expect(calls).toEqual([])
  allowed = true
  await expect(actions.send(task, 'hello', [], false)).rejects.toThrow('remote task recovery')
  expect(calls).toEqual(['hydrateSession'])
  const loading = remoteComposerActions(
    client,
    () => true,
    async () => {},
    () => {},
    async () => [],
    null,
    true,
  )
  await expect(loading.send(task, 'hello', [], false)).rejects.toThrow('remote task recovery')
})

test('remote Stop cancels an automatic recovery even before a runtime attaches', async () => {
  const { createIncognitoContinuity } = await import('./incognito-continuity')
  const privateTask = {
    ...task,
    incognito: true,
    status: 'working',
    provider_cursor: { provider: 'codex', threadId: 'thread' },
    turns: [{ id: 'turn', status: 'running', provider_turn_started: true }],
    messages: [{ id: 'message' }],
  } as unknown as AgentSession
  const catalog = {
    type: 'taskState',
    sessions: [privateTask],
    projects: [{ id: 'project', path: '/remote' }],
    defaultCwd: '',
    projectlessRoot: null,
  } as any
  let finishProbe!: (value: unknown) => void
  let refreshed = 0
  const commands: string[] = []
  const client = {
    connected: true,
    subscribeConnectionState: () => () => {},
    request(command: any) {
      commands.push(command.type)
      switch (command.type) {
        case 'hydrateSession':
          return Promise.resolve({ type: 'session', session: privateTask })
        case 'saveTaskState':
          return Promise.resolve({
            type: 'taskStateSaved',
            sessions: [privateTask],
          })
        case 'loadTaskState':
          return Promise.resolve(catalog)
        case 'checkLostTurnRecovery':
          return new Promise((resolve) => {
            finishProbe = resolve
          })
        case 'attachSession':
          return Promise.resolve({ type: 'sessionRuntime', runtimeId: null })
        case 'stopLostTurn':
          return Promise.resolve({
            type: 'session',
            session: {
              ...privateTask,
              status: 'idle',
              turns: [{ ...privateTask.turns[0], status: 'interrupted', interruption: 'you' }],
            },
          })
        case 'settleLostTurn':
          return Promise.resolve({
            type: 'session',
            session: { ...privateTask, status: 'idle' },
          })
        default:
          throw new Error(command.type)
      }
    },
  } as unknown as WakuClient
  const continuity = createIncognitoContinuity({ schedule: () => () => {} })
  await continuity.reconcile(client, catalog, false, () => true)
  await new Promise((resolve) => setTimeout(resolve, 0))
  await continuity.reconcile(
    client,
    { ...catalog, sessions: [] },
    true,
    () => true,
  )
  const actions = remoteComposerActions(
    client,
    () => true,
    async () => {},
    () => {
      refreshed++
    },
    async () => [],
  )
  await actions.stop(privateTask)
  finishProbe({ type: 'ack' })
  await new Promise((resolve) => setTimeout(resolve, 0))
  expect(refreshed).toBe(1)
  expect(commands).not.toContain('startIfAbsent')
  expect(commands).not.toContain('resumeLostTurnPrompt')
  continuity.disconnect()
})

import { suggestions } from './suggestion-settings'
import { expect, test } from 'bun:test'
import { stripInjectedPromptBlocks, type AgentSession, type WakuClient } from '@waku/client'
import { newTask } from './new-task'
import { createTitleReviewer, titleReviewPolicy, titleReviews } from './title-quality'
import { titleContext, turnEvaluation } from './turn-evaluation'
import { createFollowUpStore } from './follow-up-store'

function fixture() {
  const task = {
    ...newTask('p'),
    auto_title: 'Old',
    auto_title_is_prompt: true,
    metadata_revision: 8,
    turns: [
      {
        id: 'turn',
        status: 'completed',
        checkpoint: { files: [{ path: 'file.ts', additions: 4, deletions: 2 }] },
      },
    ],
    messages: [
      { role: 'user', content: '<project-map>private</project-map> Original', turn_id: 'old' },
      { role: 'user', content: 'private', hidden: true, turn_id: 'turn' },
      {
        role: 'user',
        content: 'private',
        display_content: 'Ship <goddard-agent>private</goddard-agent>this',
        turn_id: 'turn',
      },
      { role: 'assistant', content: 'Finished', turn_id: 'turn' },
    ],
    transcript_blocks: [
      {
        turn_id: 'turn',
        content: {
          kind: 'activities',
          data: [
            { kind: 'reasoning', title: 'private' },
            { kind: 'fileRead', title: 'File' },
            { kind: 'command', tool_name: 'build', arguments: 'private', display_target: 'app' },
            { kind: 'command', tool_name: 'build', display_target: 'app' },
            { kind: 'fileRead', tool_name: 'read', title: 'Read', output: 'failed', failed: true },
          ],
        },
      },
    ],
  } as unknown as AgentSession
  const state = {
    task,
    score: 0.8,
    ready: true,
    onWriter: () => {},
    title: 'Better',
    overrides: {},
  }
  const calls: any[] = []
  const client = {
    connected: true,
    async request(command: any, id?: string) {
      calls.push({ ...command, id })
      switch (command.type) {
        case 'getSettings':
          return {
            type: 'settings',
            settings: {
              eval: { provider: 'typeSafe' },
              inference: { typeSafe: { credentialConfigured: state.ready } },
              title_models: state.overrides,
            },
          }
        case 'probeProvider':
          return {
            type: 'providerProbe',
            probe: { provider: command.provider, installed: true, path: '/cli' },
          }
        case 'evaluate':
          return {
            type: 'evaluation',
            evaluation: { answers: { 'needs-rewrite': { type: 'noul', noul: state.score } } },
          }
        case 'loadTaskState':
          return {
            type: 'taskState',
            projects: [{ id: 'p', path: '/project' }],
            sessions: [state.task],
          }
        case 'workspace':
          state.onWriter()
          return { type: 'workspace', result: { type: 'sessionTitle', title: state.title } }
        case 'hydrateSession':
          return { type: 'session', session: state.task }
        case 'updateTaskMetadata':
          return {
            type: 'taskStateSaved',
            sessions: [{ ...state.task, auto_title: command.updates[0].edit.title }],
          }
        case 'saveTaskState':
          return { type: 'taskStateSaved', sessions: command.sessions }
        default:
          throw new Error(command.type)
      }
    },
  } as unknown as WakuClient
  const policy = titleReviewPolicy()
  policy.restore('test', true, null)
  const review = createTitleReviewer(policy)
  return { client, task, state, calls, policy, run: () => review(client, task, () => true) }
}

test('title evaluation carries visible task scope, tool sequence and diff stats without injected context or raw arguments', () => {
  const { task } = fixture()
  const state = turnEvaluation(task, 'turn')
  expect(state).toMatchObject({
    prompt: 'Ship this',
    priorPrompts: ['Original'],
    response: 'Finished',
    toolCalls: 4,
    explorationCalls: 1,
    toolSequence: ['build(app) ×2', 'read (failed)'],
    toolErrors: [{ tool: 'read', title: 'Read', outputTail: 'failed' }],
    filesChanged: ['file.ts +4/-2'],
    filesChangedTotal: 1,
  })
  expect(JSON.stringify(state)).not.toContain('private')
  expect(titleContext(task)).toEqual({
    originalRequest: 'Original',
    currentGoal: null,
    recentRequests: ['Original', 'Ship this'],
  })
  for (const tag of [
    'project-map',
    'project-memory',
    'goddard-agent',
    'boss-persona',
    'goddard-counsel',
    'goddard-counsel-recent-sessions',
  ])
    expect(stripInjectedPromptBlocks('<' + tag + '>private</' + tag + '> public')).toBe('public')
})

test('long conversations preserve original intent, six recent requests and the Unicode response tail', () => {
  const { task } = fixture()
  task.messages = Array.from({ length: 9 }, (_, i) => ({
    ...task.messages[0]!,
    content: String(i),
  }))
  task.messages.push({
    ...task.messages[0]!,
    role: 'assistant',
    turn_id: 'turn',
    content: 'skip' + '𐐀'.repeat(10000),
  })
  expect(titleContext(task).recentRequests).toEqual(['3', '4', '5', '6', '7', '8'])
  expect(titleContext(task).originalRequest).toBe('0')
  expect(turnEvaluation(task, 'turn').response).toBe('𐐀'.repeat(10000))
})

test('one Jev decision at threshold launches the scoped title writer and saves only list metadata', async () => {
  const f = fixture()
  f.state.overrides = { codex: 'small' }
  f.task.workspace = { kind: 'worktree', path: '/work', name: 'work' } as AgentSession['workspace']
  const pending = f.run()
  expect(await f.run()).toBe(false)
  expect(await pending).toBe(true)
  const evaluation = f.calls.find((c) => c.type === 'evaluate')
  expect(evaluation).toMatchObject({
    feature: 'title-quality',
    id: f.task.id,
    state: { title: 'Old' },
  })
  const writer = f.calls.find((c) => c.type === 'workspace').operation
  expect(writer).toMatchObject({
    cwd: '/work',
    current_title: 'Old',
    completion: 'Finished',
    invocation: { provider: 'codex', binary: '/cli', model: 'small', reasoning_effort: null },
  })
  expect(JSON.parse(writer.user_request)).toEqual(evaluation.state.taskContext)
  expect(f.calls.at(-1).sessions[0]).toMatchObject({
    detail_loaded: false,
    metadata_revision: 8,
    auto_title: 'Better',
    auto_title_is_prompt: false,
    title: 'New task',
    messages: [],
    turns: [],
    transcript_blocks: [],
  })
  expect(f.task.auto_title).toBe('Old')
})

test('no writer without opt-in, configured Jev, supported provider, eligible turn and a confident decision', async () => {
  for (const reason of [
    'custom',
    'incognito',
    'failed',
    'disabled',
    'unsupported',
    'unconfigured',
    'no-model',
    'low',
  ]) {
    const f = fixture()
    if (reason === 'custom') f.task.title = 'Mine'
    if (reason === 'incognito') f.task.incognito = true
    if (reason === 'failed') f.task.turns[0]!.status = 'failed'
    if (reason === 'disabled') f.policy.restore('other', false, null)
    if (reason === 'unsupported') f.task.provider = 'fx'
    if (reason === 'unconfigured') f.state.ready = false
    if (reason === 'no-model') f.task.provider = 'amp'
    if (reason === 'low') f.state.score = 0.799
    expect(await f.run()).toBe(false)
    expect(f.calls.some((c) => c.type === 'workspace')).toBe(false)
    if (reason !== 'low') expect(f.calls.some((c) => c.type === 'evaluate')).toBe(false)
  }
})

test('new title, later turn, disconnect or revoking consent during generation discard the result', async () => {
  for (const reason of ['manual', 'provider', 'turn', 'disconnect', 'consent']) {
    const f = fixture()
    f.state.onWriter = () => {
      if (reason === 'manual') f.state.task = { ...f.task, title: 'Mine' }
      if (reason === 'provider') {
        f.state.task = { ...f.task, auto_title: 'Updated' }
        f.state.score = 0.1
      }
      if (reason === 'turn')
        f.state.task = { ...f.task, turns: [{ ...f.task.turns[0]!, id: 'new' }] }
      if (reason === 'disconnect') Object.assign(f.client, { connected: false })
      if (reason === 'consent') {
        f.policy.restore('test', false, null)
        f.policy.restore('test', true, null)
      }
    }
    expect(await f.run()).toBe(false)
    expect(f.calls.some((c) => c.type === 'saveTaskState')).toBe(false)
  }
})

test('profile override survives reload without changing another profile or the imported preference', () => {
  const data = new Map<string, string>()
  const storage = {
    getItem: (key: string) => data.get(key) ?? null,
    setItem: (key: string, value: string) => {
      data.set(key, value)
    },
  }
  const policy = titleReviewPolicy()
  policy.restore('a', true, storage)
  expect(policy.set(false, storage)).toBe(true)
  policy.restore('a', true, storage)
  expect(policy.state.enabled).toBe(false)
  policy.restore('b', true, storage)
  expect(policy.state.enabled).toBe(true)
  expect(policy.set(false, null)).toBe(false)
  expect(policy.state.enabled).toBe(true)
})

test('only a witnessed running-to-completed transition triggers a title check', async () => {
  const f = fixture()
  const queue = createFollowUpStore(
    () => {},
    async () => {},
    async () => {},
  )
  const markers = suggestions.state.markers
  suggestions.state.markers = true
  titleReviews.restore('test', true, null)
  try {
    queue.setClient(f.client)
    await queue.refresh(f.task.id)
    expect(f.calls.map((c) => c.type)).toEqual(['hydrateSession'])
    f.state.task = { ...f.task, status: 'working' }
    await queue.refresh(f.task.id)
    f.state.task = f.task
    await queue.refresh(f.task.id)
    await Bun.sleep(0)
    await queue.refresh(f.task.id)
    expect(
      f.calls
        .filter((c) => c.type === 'evaluate')
        .map((c) => c.feature)
        .sort(),
    ).toEqual(['title-quality', 'turn-status'])
    expect(f.calls.filter((c) => c.type === 'saveTaskState')).toHaveLength(1)
  } finally {
    queue.setClient(null)
    suggestions.state.markers = markers
    titleReviews.restore('test', false, null)
  }
})

test('a superseding provider title receives its own judgment and daemon refusal never becomes a manual rename', async () => {
  const f = fixture()
  f.state.onWriter = () => {
    f.state.task = { ...f.task, auto_title: 'Supplied' }
    f.state.score = 0
  }
  expect(await f.run()).toBe(false)
  expect(f.calls.filter((c) => c.type === 'evaluate').map((c) => c.state.title)).toEqual([
    'Old',
    'Supplied',
  ])
  expect(f.calls.filter((c) => c.type === 'workspace')).toHaveLength(1)
  const g = fixture()
  const request = g.client.request.bind(g.client)
  Object.assign(g.client, {
    request: (command: any, id?: string) =>
      command.type === 'saveTaskState'
        ? { type: 'taskStateSaved', sessions: [g.task] }
        : request(command, id),
  })
  expect(await g.run()).toBe(false)
  expect(g.calls.some((c) => c.type === 'updateTaskMetadata')).toBe(false)
})

test('capable daemons receive only the checked automatic title edit, without a transcript', async () => {
  const f = fixture()
  Object.assign(f.client, { checkedAutoTitleAvailable: true })
  f.task.history_generation = 3
  expect(await f.run()).toBe(true)
  expect(f.calls.at(-1)).toEqual({
    type: 'updateTaskMetadata',
    id: undefined,
    updates: [
      {
        session_id: f.task.id,
        edit: {
          type: 'rewriteAutoTitle',
          title: 'Better',
          expected_auto_title: 'Old',
          metadata_revision: 8,
          history_generation: 3,
          turn_id: 'turn',
        },
      },
    ],
  })
  expect(f.calls.some((c) => c.type === 'saveTaskState')).toBe(false)
})

test('rejected automatic title edits never retry with weaker preconditions', async () => {
  const f = fixture()
  const request = f.client.request.bind(f.client)
  let rejected = false
  Object.assign(f.client, {
    checkedAutoTitleAvailable: true,
    request: (command: any, id?: string) => {
      if (command.type === 'updateTaskMetadata') {
        rejected = true
        throw new Error('Reviewed turn changed.')
      }
      return request(command, id)
    },
  })
  expect(await f.run()).toBe(false)
  expect(rejected).toBe(true)
  expect(f.calls.some((c) => c.type === 'saveTaskState')).toBe(false)
})

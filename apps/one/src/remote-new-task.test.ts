import { expect, test } from 'bun:test'
import type { WakuClient, AgentSession } from '@waku/client'
import { proxy } from 'onyxia/valtio'
import { createRemoteTaskSelection } from './remote-task-selection'
import { startReleaseSession } from './review-release-task'
import { startRemoteTask } from './remote-new-task'
import { newTask } from './new-task'
import { PromptDeliveryUncertainError } from './send-prompt'

test('opening a project draft does not attach, save or send and host replacement releases it', () => {
  const hosts = proxy({ valid: true })
  const selection = createRemoteTaskSelection(
    hosts,
    async () => {
      throw new Error('unexpected connection')
    },
    () => {
      throw new Error('unexpected resolution')
    },
  )
  try {
    expect(selection.beginDraft('host', 'project', () => hosts.valid)).toBe(true)
    const current = selection.captureDraft()
    expect(current()).toBe(true)
    expect(selection.state.sessionId).toBeNull()
    expect(selection.state.draftProjectId).toBe('project')
    hosts.valid = false
    expect(current()).toBe(false)
    expect(selection.state.hostId).toBeNull()
    expect(selection.beginDraft('host', 'project', () => false)).toBe(false)
  } finally {
    selection.dispose()
  }
})

test('a reserved incognito command cannot start a regular remote task', async () => {
  const calls: string[] = []
  const client = {
    connected: true,
    request: async ({ type }: { type: string }) => {
      calls.push(type)
      if (type === 'loadTaskState')
        return { type: 'taskState', projects: [{ id: 'p', path: '/repo' }], sessions: [] }
      throw new Error('unexpected request')
    },
  } as unknown as WakuClient
  let claimed = false
  await expect(
    startRemoteTask(
      client,
      () => true,
      newTask('p'),
      '/repo',
      '/incognito secret',
      [],
      undefined,
      () => {
        claimed = true
      },
    ),
  ).rejects.toThrow('Use /incognito in a new task')
  expect(claimed).toBe(false)
  expect(calls).toEqual(['loadTaskState'])
})
function fixture(
  switchAt = '',
  loseAck = false,
  worktree = false,
  change?: 'repoint' | 'movedDuringAttach' | 'started' | 'attachment' | 'edited' | 'differentTurn' | 'startedDuringAttach',
) {
  const calls: string[] = []
  let saved: AgentSession | undefined
  let current = true
  let claimed = false
  let prompt: { turnId: string; messageId: string; prompt: string; configuration: { provider: string } } | undefined
  const client = {
    connected: true,
    async request(command: any) {
      calls.push(command.type)
      if (switchAt === command.type) current = false
      switch (command.type) {
        case 'loadTaskState':
          return {
            type: 'taskState',
            projects: [{ id: 'p', path: (change === 'repoint' && saved) ||
              (change === 'movedDuringAttach' && calls.includes('attachSession')) ? '/moved' : '/repo' }],
            sessions: saved ? [saved] : [],
          }
        case 'getSettings':
          return { type: 'settings', settings: {
            eval: { provider: 'typeSafe' },
            inference: { typeSafe: { credentialConfigured: true } },
            disabled_providers: [],
          } }
        case 'probeProvider':
          return { type: 'providerProbe', probe: {
            provider: command.provider, installed: command.provider === 'claude', models: [],
          } }
        case 'routeTask':
          return { type: 'routeDecision', decision: {
            target: { provider: 'claude', model: 'alpha' }, reason: 'class-map',
          } }
        case 'saveTaskState':
          saved = command.sessions[0]
          return { type: 'taskStateSaved', sessions: [saved] }
        case 'hydrateSession':
          if (saved && (change === 'started' ||
              (change === 'startedDuringAttach' && calls.includes('attachSession'))))
            return { type: 'session', session: {
              ...saved, turns: [{ ...saved.turns[0], provider_turn_started: true }],
            } }
          if (saved && change === 'attachment')
            return { type: 'session', session: {
              ...saved, messages: [{ ...saved.messages[0], attachments: [{ path: '/different' }] }],
            } }
          if (saved && change === 'edited')
            return { type: 'session', session: {
              ...saved, messages: [{ ...saved.messages[0], content: 'edited elsewhere' }],
            } }
          if (saved && change === 'differentTurn')
            return { type: 'session', session: {
              ...saved, messages: [{ ...saved.messages[0], turn_id: 'other' }],
            } }
          return { type: 'session', session: saved }
        case 'attachSession':
          return { type: 'sessionRuntime', runtimeId: 'runtime' }
        case 'workspace':
          if (command.operation.type === 'createWorktree') {
            expect(command.operation).toMatchObject({
              base_ref: 'topic', project_path: '/repo', sync_default_branch: true, sync_branches: ['topic'],
            })
            return {
              type: 'workspace',
              result: { type: 'worktreeCreated', worktree: { path: '/linked', name: 'linked' } },
            }
          }
          if (worktree) expect(command.operation.cwd).toBe('/linked')
          return { type: 'workspace', result: { type: 'ack' } }
        case 'promptWithConfiguration':
          prompt = command
          if (loseAck) throw new Error('offline')
          return { type: 'ack' }
        default:
          throw new Error(command.type)
      }
    },
  } as unknown as WakuClient
  const task = newTask('p')
  if (worktree) task.workspace = { kind: 'newWorktree', baseBranch: 'topic' }
  return {
    task,
    client,
    calls,
    send: (path = '/repo', worktreeCreated?: (path: string) => void) =>
      startRemoteTask(
        client,
        () => current,
        task,
        path,
        'hello',
        [],
        undefined,
        () => {
          claimed = true
        },
        worktreeCreated,
        { syncDefault: true, syncBranches: ['topic'] },
      ),
    read: () => ({ claimed, saved, prompt }),
  }
}
test('explicit send persists the first turn and reuses the identical task and message IDs', async () => {
  const f = fixture()
  await f.send()
  const { claimed, saved, prompt } = f.read()
  expect(claimed).toBe(true)
  expect(prompt?.messageId).toBe(saved?.messages[0]?.id)
  expect(prompt?.turnId).toBe(saved?.turns[0]?.id)
  expect(prompt?.prompt).toBe('hello')
  expect(f.calls.indexOf('saveTaskState')).toBeLessThan(f.calls.indexOf('promptWithConfiguration'))
  await expect(f.send()).rejects.toThrow()
  expect(f.calls.filter((c) => c === 'promptWithConfiguration')).toHaveLength(1)
})
test('stale checkout and navigation races block provider dispatch', async () => {
  const moved = fixture()
  await expect(moved.send('/elsewhere')).rejects.toThrow()
  expect(moved.read().claimed).toBe(false)
  for (const step of ['loadTaskState', 'saveTaskState', 'attachSession', 'workspace']) {
    const f = fixture(step)
    await expect(f.send()).rejects.toThrow()
    expect(f.calls).not.toContain('promptWithConfiguration')
  }
})
test('lost prompt acknowledgement remains uncertain and is not replayed', async () => {
  const f = fixture('', true)
  await expect(f.send()).rejects.toBeInstanceOf(PromptDeliveryUncertainError)
  expect(f.calls.filter((c) => c === 'promptWithConfiguration')).toHaveLength(1)
})

test('a saved remote new-task draft restores to its project slot without creating a task', async () => {
  const { remoteDraftStore } = await import('./remote-composer')
  const { restoreProjectDraft, savedDraftKey, readSaved } = await import('./saved-drafts')
  const calls: string[] = []
  const store = remoteDraftStore({})
  store.setClient({
    request: async (command: { type: string }) => {
      calls.push(command.type)
      if (command.type === 'getSettings')
        return { type: 'settings', settings: { composer_drafts_experiment_enabled: true } }
      if (command.type === 'loadComposerDrafts') return { type: 'composerDrafts', drafts: {} }
      return { type: 'ack' }
    },
  } as unknown as WakuClient)
  await store.load()
  const owner = JSON.stringify(['remote', 'host'])
  const key = savedDraftKey(owner, 'project', 'new:project')
  const saved = { id: 'parked', created_at: 123, draft: { text: 'unsent' } }
  const records = new Map([[key, JSON.stringify([saved])]])
  const storage = {
    getItem: (k: string) => records.get(k) ?? null,
    setItem: (k: string, v: string) => records.set(k, v),
  } as unknown as Storage
  const opened: (string | null)[] = []
  const restored = await restoreProjectDraft(
    storage,
    store,
    { key, slot: 'new:project', saved },
    {
      name: 'Project',
      canStart: true,
      sessions: [],
      open: async (id) => {
        opened.push(id)
        return true
      },
    },
    savedDraftKey(owner, 'project', 'task'),
  )
  expect(restored).toBe(true)
  expect(opened).toEqual([null])
  expect(store.drafts['new:project']?.draft.text).toBe('unsent')
  expect(readSaved(storage, key)).toEqual([])
  expect(calls).toEqual(['getSettings', 'loadComposerDrafts', 'applyComposerDraftChanges'])
})

test('remote worktree uses the chosen base and saves the resulting checkout before prompting', async () => {
  const f = fixture('', false, true)
  await f.send()
  expect(f.read().saved?.workspace).toMatchObject({
    kind: 'worktree',
    path: '/linked',
    baseBranch: 'topic',
  })
  expect(f.calls.filter((type) => type === 'saveTaskState')).toHaveLength(2)
  expect(f.calls.at(-1)).toBe('promptWithConfiguration')
  const stale = fixture('workspace', false, true)
  const paths: string[] = []
  await expect(stale.send('/repo', (path) => paths.push(path))).rejects.toThrow()
  expect(paths).toEqual(['/linked'])
  expect(stale.calls.filter((type) => type === 'saveTaskState')).toHaveLength(1)
  expect(stale.calls).not.toContain('promptWithConfiguration')
})

test('failed checkout checkpoint stops before task update or prompt and reports the path', async () => {
  const f = fixture('', false, true)
  await expect(
    f.send('/repo', () => {
      throw new Error('storage unavailable')
    }),
  ).rejects.toThrow('/linked')
  expect(f.calls.filter((type) => type === 'saveTaskState')).toHaveLength(1)
  expect(f.calls).not.toContain('promptWithConfiguration')
})

test('a project repointed after task creation cannot receive the prepared prompt or worktree', async () => {
  for (const worktree of [false, true]) {
    const f = fixture('', false, worktree, 'repoint')
    await expect(f.send()).rejects.toThrow('project checkout changed')
    expect(f.calls).not.toContain('workspace')
    expect(f.calls).not.toContain('attachSession')
    expect(f.read().prompt).toBeUndefined()
  }
})

test('a first prompt cannot replay a started turn or use another turn’s message', async () => {
  for (const change of ['started', 'attachment', 'edited', 'differentTurn', 'startedDuringAttach'] as const) {
    const f = fixture('', false, false, change)
    await expect(f.send()).rejects.toThrow('new task changed')
    expect(f.read().prompt).toBeUndefined()
  }
})

test('moving the project during runtime attachment blocks the first provider request', async () => {
  const f = fixture('', false, false, 'movedDuringAttach')
  await expect(f.send()).rejects.toThrow('project checkout changed')
  expect(f.calls).toContain('attachSession')
  expect(f.calls).not.toContain('promptWithConfiguration')
})

test('remote Auto registers and prompts on the same route and abandons stale decisions', async () => {
  const routed = fixture()
  routed.task.auto_route = true
  await routed.send()
  expect(routed.calls.indexOf('routeTask')).toBeLessThan(routed.calls.indexOf('saveTaskState'))
  const { saved, prompt } = routed.read()
  expect(saved?.route_decision?.target.provider).toBe('claude')
  expect(saved?.provider).toBe('claude')
  expect(saved?.auto_route).toBe(false)
  expect(prompt?.configuration.provider).toBe('claude')
  expect(prompt?.turnId).toBe(saved?.turns[0]?.id)

  const stale = fixture('routeTask')
  stale.task.auto_route = true
  await expect(stale.send()).rejects.toThrow('remote draft changed')
  expect(stale.read().claimed).toBe(false)
  expect(stale.calls).not.toContain('saveTaskState')
  expect(stale.calls).not.toContain('promptWithConfiguration')
})

test('a confirmed release sends one fresh local-checkout task on the selected daemon', async () => {
  const f = fixture()
  const prompt = 'Cut a release for the approved range base..frontier.'
  const task = await startReleaseSession(
    { client: f.client, current: item => item.projectId === 'p' && item.cwd === '/repo' },
    { id: 'p', path: '/repo' }, prompt, () => true,
    { lastProvider: 'codex', lastModel: null, lastReasoningEffort: null,
      lastServiceTier: null, lastContextWindow: null },
    'autoAcceptEdits',
  )
  const { saved, prompt: sent } = f.read()
  expect(task.id).not.toBe(f.task.id)
  expect(saved?.id).toBe(task.id)
  expect(saved?.workspace).toEqual({ kind: 'local' })
  expect(sent?.prompt).toBe(prompt)
  expect(sent?.messageId).toBe(saved?.messages[0]?.id)
  expect(f.calls.filter(call => call === 'promptWithConfiguration')).toHaveLength(1)
})

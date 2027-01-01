import { watchPromptWarnings } from './prompt-warning'
import { existingCheckoutReply } from './existing-checkout.fixture'
import { watchPromptSubmissions, type SentPrompt } from './prompt-landing'
import { promptConfigurationForSession } from '@waku/client'
import { transcriptRows } from './transcript-rows'
import type { SavedTranscript } from './transcript-data'
import { continuePrompt, continueState, continuationTarget, userStopped } from './continue-turn'
import { expect, test } from 'bun:test'
import type { AgentSession, WakuClient } from '@waku/client'
import {
  loadComposerTarget,
  PromptDeliveryUncertainError,
  sendLocalComposerPrompt,
  sendPrompt,
} from './send-prompt'
import { createComposerDraftStore } from './composer-draft-store'
import { createQueueSaveJournal } from './queue-save-journal'
import { newTask, prepareNewTask } from './new-task'

const replacement = { turnId: 'replacement-turn', messageId: 'replacement-message' }

function fixture(
  changeAt: number | null,
  change: (task: AgentSession) => AgentSession = (task) => ({
    ...task,
    turns: [...task.turns, { id: 'other', turn_count: 2 } as AgentSession['turns'][number]],
  }),
) {
  const selected = {
    id: 'task',
    project_id: 'project',
    provider: 'codex',
    runtime_mode: 'full-access',
    status: 'idle',
    history_generation: 4,
    metadata_revision: 2,
    workspace: { kind: 'worktree', path: '/work' },
    turns: [{ id: 'retained', turn_count: 1, status: 'completed' }],
    messages: [],
  } as unknown as AgentSession
  const calls: string[] = []
  const requests: Array<{ type: string }> = []
  let hydrations = 0
  const client = {
    connected: true,
    request: async (command: { type: string }) => {
      const checkout = existingCheckoutReply(command)
      if (checkout) return checkout
      calls.push(command.type)
      requests.push(command)
      if (command.type === 'hydrateSession') {
        hydrations++
        return {
          type: 'session',
          session: hydrations === changeAt ? change(selected) : selected,
        }
      }
      if (command.type === 'loadTaskState')
        return { type: 'taskState', projects: [{ id: 'project', path: '/repo' }] }
      if (command.type === 'closeSession') return { type: 'ack' }
      if (command.type === 'getSettings') return { type: 'settings', settings: {} }
      if (command.type === 'probeProvider')
        return { type: 'providerProbe', probe: { installed: true, path: '/bin/provider' } }
      if (command.type === 'start') return { type: 'started' }
      if (command.type === 'attachSession') return { type: 'sessionRuntime', runtimeId: 'runtime' }
      if (command.type === 'workspace') return { type: 'workspace', result: { type: 'ack' } }
      if (command.type === 'rewindReplacementPrompt' || command.type === 'promptWithConfiguration')
        return { type: 'ack' }
      if (command.type === 'saveTaskState') return { type: 'taskStateSaved' }
      throw new Error(`Unexpected ${command.type}`)
    },
  } as unknown as WakuClient
  return { client, selected, calls, requests }
}

test('a replacement is withheld when task history changes at any send handoff', async () => {
  for (const changeAt of [1, 2, 3]) {
    const item = fixture(changeAt)
    await expect(
      sendPrompt(
        item.client,
        item.selected,
        'edited',
        async () => {},
        undefined,
        undefined,
        [],
        true,
        replacement,
      ),
    ).rejects.toThrow('task changed after the rewind')
    expect(item.calls).not.toContain('rewindReplacementPrompt')
    if (changeAt === 1) expect(item.calls).not.toContain('workspace')
  }
})

test('a stale composer cannot send into a changed project or checkout', async () => {
  const changes: Array<(task: AgentSession) => AgentSession> = [
    (task) => ({ ...task, project_id: 'another-project' }),
    (task) => ({ ...task, workspace: { kind: 'local' } }),
    (task) => ({ ...task, workspace: { kind: 'worktree', path: '/other', name: 'other' } }),
    (task) => ({ ...task, workspace: { kind: 'worktree', path: '/work', name: 'work', branch: 'another' } }),
    (task) => ({ ...task, incognito: true }),
  ]
  for (const change of changes) {
    const item = fixture(1, change)
    await expect(sendPrompt(item.client, item.selected, 'queued from the old checkout', async () => {}))
      .rejects.toThrow('task workspace changed')
    expect(item.calls).toEqual(['hydrateSession'])
  }
})

test('an ordinary message cannot follow a rewind into a different history', async () => {
  const item = fixture(1, task => ({ ...task, history_generation: 5 }))
  await expect(sendPrompt(item.client, item.selected, 'stale', async () => {}))
    .rejects.toThrow('history changed')
  expect(item.calls).toEqual(['hydrateSession'])
})

test('steering stays bound to the running turn while follow-ups can span turns', async () => {
  for (const status of ['completed', 'running'] as const) {
    const item = fixture(1, task => ({
      ...task,
      turns: [{ ...task.turns[0]!, id: status === 'running' ? 'next' : 'retained', status }],
    }))
    item.selected.turns[0]!.status = 'running'
    await expect(loadComposerTarget(item.client, item.selected, true)).rejects.toThrow('active turn changed')
    expect(item.calls).toEqual(['hydrateSession'])
  }
  const item = fixture(1)
  item.selected.turns[0]!.status = 'running'
  expect((await loadComposerTarget(item.client, item.selected)).turns.at(-1)?.id).toBe('other')
})

test('composer queue preflight accepts live activity but rejects changed delivery scope', async () => {
  const active = fixture(1, task => ({ ...task, status: 'working' }))
  expect((await loadComposerTarget(active.client, active.selected)).status).toBe('working')
  for (const change of [
    { incognito: true }, { archived_at: 123 }, { project_id: 'other' }, { model: 'other' },
    { workspace: { kind: 'worktree' as const, name: 'work', path: '/work', adoptedBy: 'next' } },
  ]) {
    const item = fixture(1, task => ({ ...task, ...change, status: 'working' }))
    await expect(loadComposerTarget(item.client, item.selected)).rejects.toThrow()
    expect(item.calls).toEqual(['hydrateSession'])
  }
})

test('the first prompt after a checkout move informs the provider without changing the transcript', async () => {
  const item = fixture(null)
  item.selected.workspace_moved_from = '/old'
  await sendPrompt(item.client, item.selected, 'Continue', async () => {})
  const sent = item.requests.find((request) => request.type === 'promptWithConfiguration')
  expect(sent).toMatchObject({
    prompt: expect.stringContaining('moved to /work. The checkout it ran in before, /old'),
    presentation: { content: 'Continue', displayContent: 'Continue' },
  })
  expect(item.requests.at(-1)).toMatchObject({
    type: 'saveTaskState',
    sessions: [{ workspace_moved_from: null }],
  })
})

test.each(['accepted', 'other message', 'other turn', 'later revision'] as const)(
  'move acknowledgement after metadata changes requires the submitted message and turn: %s',
  async scenario => {
    const item = fixture(2, task => {
      const sent = item.requests.find(row => row.type === 'promptWithConfiguration') as unknown as {
        messageId: string
        turnId: string
      }
      return {
        ...task,
        metadata_revision: scenario === 'later revision' ? 4 : 3,
        messages: [{
          id: scenario === 'other message' ? 'other' : sent.messageId,
          turn_id: scenario === 'other turn' ? 'other' : sent.turnId,
          role: 'user',
          content: 'Continue',
        } as AgentSession['messages'][number]],
      }
    })
    item.selected.workspace_moved_from = '/old'
    await sendPrompt(item.client, item.selected, 'Continue', async () => {})
    expect(item.calls.includes('saveTaskState')).toBe(scenario === 'accepted')
  },
)

test('a project switch followed by a worktree move directs the provider to the final checkout', async () => {
  const item = fixture(null)
  item.selected.workspace_move = { from: '/old', to: '/repo', projectSwitch: true, crossRepo: true }
  item.selected.workspace_moved_from = '/repo'
  await sendPrompt(item.client, item.selected, 'Continue', async () => {})
  expect(item.requests.find(row => row.type === 'start')).toMatchObject({ options: { cwd: '/work' } })
  const sent = item.requests.find(row => row.type === 'promptWithConfiguration')
  expect(sent).toMatchObject({
    prompt: expect.stringContaining('your working directory is now /work'),
    presentation: { content: 'Continue', displayContent: 'Continue' },
  })
  expect(sent).toMatchObject({ prompt: expect.stringContaining('different repository') })
  expect(sent).toMatchObject({ prompt: expect.stringContaining('before, /old') })
  expect(item.requests.at(-1)).toMatchObject({
    type: 'saveTaskState',
    sessions: [{ workspace_move: null, workspace_moved_from: null }],
  })
})

test.each([
  ['/repo', undefined, true],
  ['/repo', '/unrelated', true],
  ['/unrelated', '/unrelated', true],
  ['/repo', '/repo', false],
] as const)('rejects mismatched pending moves (%s, %s, %s)', async (to, from, projectSwitch) => {
  const item = fixture(null)
  item.selected.workspace_move = { from: '/old', to, projectSwitch }
  item.selected.workspace_moved_from = from
  await expect(sendPrompt(item.client, item.selected, 'Continue', async () => {})).rejects.toThrow('moved again')
  expect(item.calls).not.toContain('promptWithConfiguration')
  expect(item.calls).not.toContain('saveTaskState')
})

test('a delayed acknowledgement preserves a changed worktree origin after switching projects', async () => {
  const item = fixture(2, task => ({ ...task, workspace_moved_from: '/another' }))
  item.selected.workspace_move = { from: '/old', to: '/repo', projectSwitch: true }
  item.selected.workspace_moved_from = '/repo'
  await sendPrompt(item.client, item.selected, 'Continue', async () => {})
  expect(item.calls).toContain('promptWithConfiguration')
  expect(item.calls).not.toContain('saveTaskState')
})

test('an acknowledged prompt cannot clear a newer workspace move', async () => {
  const item = fixture(2, (task) => ({ ...task, metadata_revision: 3, workspace_moved_from: '/newer' }))
  item.selected.workspace_moved_from = '/old'
  await sendPrompt(item.client, item.selected, 'Continue', async () => {})
  expect(item.calls).toContain('promptWithConfiguration')
  expect(item.calls).not.toContain('saveTaskState')
})

test.each([false, true])('first-send retries reuse the same worktree when the first save was applied: %s', async (applied) => {
  const prepared = {
    ...prepareNewTask({ ...newTask('project'), workspace: { kind: 'newWorktree' } }, 'Start'),
    worktreeOptions: { syncDefault: false, syncBranches: ['release'] },
  }
  let current = prepared.task
  let creations = 0
  let saves = 0
  let prompts = 0
  const client = {
    connected: true,
    async request(command: { type: string; operation?: { type: string }; sessions?: AgentSession[] }) {
      const checkout = existingCheckoutReply(command)
      if (checkout) return checkout
      if (command.type === 'hydrateSession') return { type: 'session', session: current }
      if (command.type === 'loadTaskState')
        return { type: 'taskState', projects: [{ id: 'project', path: '/repo' }] }
      if (command.operation?.type === 'createWorktree') {
        expect(command.operation).toMatchObject({ sync_default_branch: false, sync_branches: ['release'] })
        creations++
        return { type: 'workspace', result: { type: 'worktreeCreated', worktree: { path: '/copy', name: 'copy', lfs_skipped: true } } }
      }
      if (command.type === 'saveTaskState') {
        saves++
        if (applied || saves > 1) current = command.sessions![0]!
        if (saves === 1) throw new Error('Save acknowledgement lost.')
        return { type: 'taskStateSaved', sessions: [current] }
      }
      if (command.type === 'attachSession') return { type: 'sessionRuntime', runtimeId: 'runtime' }
      if (command.type === 'workspace') return { type: 'workspace', result: { type: 'ack' } }
      if (command.type === 'promptWithConfiguration') {
        prompts++
        return { type: 'ack' }
      }
      throw new Error(`Unexpected ${command.type}`)
    },
  } as unknown as WakuClient
  const warnings: string[] = []
  const stop = watchPromptWarnings(client, (id, warning) => {
    expect(id).toBe(prepared.task.id)
    warnings.push(warning.key)
  })
  const send = () => sendPrompt(client, prepared.task, 'Start', async () => {}, undefined, prepared)
  await expect(send()).rejects.toThrow('The worktree was created at /copy')
  expect(prompts).toBe(0)
  await send()
  stop()
  expect(warnings).toEqual(['session.worktree_lfs_skipped'])
  expect(creations).toBe(1)
  expect(prompts).toBe(1)
  expect(current.workspace).toMatchObject({ kind: 'worktree', path: '/copy' })
})

test('a replacement refuses changed checkout, cursor, settings or generation', async () => {
  const changes: Array<(task: AgentSession) => AgentSession> = [
    (task) => ({ ...task, history_generation: 5 }),
    (task) => ({ ...task, metadata_revision: 3 }),
    (task) => ({ ...task, workspace: { name: 'work', ...task.workspace!, kind: 'worktree', path: '/other' } }),
    (task) => ({ ...task, provider_cursor: { provider: 'codex', threadId: 'different' } }),
    (task) => ({ ...task, model: 'another-model' }),
  ]
  for (const change of changes) {
    const item = fixture(2, change)
    await expect(
      sendPrompt(
        item.client,
        item.selected,
        'edited',
        async () => {},
        undefined,
        undefined,
        [],
        true,
        replacement,
      ),
    ).rejects.toThrow('task changed after the rewind')
    expect(item.calls).not.toContain('rewindReplacementPrompt')
  }
})

test('a replacement continues when its reviewed history stays current', async () => {
  const item = fixture(null)
  const submitted: SentPrompt[] = []
  const accepted: SentPrompt[] = []
  const stop = watchPromptSubmissions(item.client, item.selected.id,
    prompt => submitted.push(prompt), prompt => accepted.push(prompt))
  await sendPrompt(
    item.client,
    item.selected,
    'edited',
    async () => {},
    undefined,
    undefined,
    [],
    true,
    replacement,
  )
  stop()
  expect(submitted).toEqual([{ ...replacement, hidden: false }])
  expect(accepted).toEqual(submitted)
  expect(item.calls.filter((type) => type === 'hydrateSession')).toHaveLength(3)
  expect(item.calls.at(-1)).toBe('rewindReplacementPrompt')
  expect(item.requests.at(-1)).toMatchObject({
    historyGeneration: 4,
    metadataRevision: 2,
    expectedTurns: ['retained'],
    projectId: 'project',
    workspace: { kind: 'worktree', path: '/work' },
    cwd: '/work',
    prompt: 'edited',
    turnId: replacement.turnId,
    messageId: replacement.messageId,
  })
})

test('replacement send stops if its task ownership changes during preflight', async () => {
  const item = fixture(null)
  await expect(
    sendPrompt(
      item.client,
      item.selected,
      'edited',
      async () => {},
      undefined,
      undefined,
      [],
      true,
      replacement,
      undefined,
      () => {
        if (item.calls.includes('attachSession')) throw new Error('selected task changed')
      },
    ),
  ).rejects.toThrow('selected task changed')
  expect(item.calls).not.toContain('rewindReplacementPrompt')
})

test('a project switch restarts in the destination and consumes only the delivered notice', async () => {
  for (const movedAgain of [false, true]) {
    const item = fixture(movedAgain ? 2 : null, (task) => ({
      ...task, workspace_move: { from: '/other', to: '/repo', projectSwitch: true },
    }))
    item.selected.workspace = { kind: 'local' }
    item.selected.workspace_move = { from: '/old', to: '/repo', projectSwitch: true }
    await sendPrompt(item.client, item.selected, 'Continue', async () => {})
    expect(item.calls).toContain('closeSession')
    expect(item.requests.find((row) => row.type === 'start')).toMatchObject({ options: { cwd: '/repo' } })
    expect(item.requests.find((row) => row.type === 'promptWithConfiguration')).toMatchObject({
      prompt: expect.stringContaining('your working directory is now /repo'),
      presentation: { content: 'Continue', displayContent: 'Continue' },
    })
    expect(item.calls.includes('saveTaskState')).toBe(!movedAgain)
  }
})

test('local prompt recovery records only the message identity before dispatch and survives restart', async () => {
  const original = Object.getOwnPropertyDescriptor(globalThis, 'localStorage')
  const storage = new Map<string, string>()
  Object.defineProperty(globalThis, 'localStorage', {
    configurable: true,
    value: {
      getItem: (key: string) => storage.get(key) ?? null,
      setItem: (key: string, value: string) => storage.set(key, value),
    },
  })
  try {
    for (const result of ['lost', 'unexpected', 'ack']) {
      const { selected, client } = fixture(null)
      const journal = createQueueSaveJournal(result)
      const store = createComposerDraftStore(client, journal)
      await store.load()
      store.edit(selected, 'private draft text')
      const version = store.drafts[selected.id]!.version
      let sent = ''
      let recordedBeforeDispatch = false
      const dispatch = {
        connected: true,
        request(command: any) {
          if (command.type !== 'promptWithConfiguration') return client.request(command)
          sent = command.messageId
          recordedBeforeDispatch = journal.read().get(selected.id)?.messageId === sent
          if (result === 'lost') throw new Error('reply lost')
          return { type: result }
        },
      } as unknown as WakuClient
      const sending = sendLocalComposerPrompt(
        dispatch, selected, 'private draft text', async () => {}, [], undefined,
        () => {}, store.recordDirectPrompt,
      )
      if (result === 'ack') {
        expect(await sending).toBe(sent)
        expect(recordedBeforeDispatch).toBe(true)
        store.clearSubmitted(selected, version)
        await store.finishQueueSave(selected, sent)
        expect(journal.read().size).toBe(0)
        continue
      }
      try {
        await sending
        throw new Error('Expected an uncertain delivery')
      } catch (cause) {
        if (!(cause instanceof PromptDeliveryUncertainError)) throw cause
        expect(cause.messageId).toBe(sent)
        store.markUncertain(selected.id, sent, version)
      }
      expect(sent).toBeTruthy()
      expect(recordedBeforeDispatch).toBe(true)
      expect([...storage.values()].join('')).not.toContain('private draft text')
      const restarted = createComposerDraftStore(client, createQueueSaveJournal(result))
      expect(restarted.beginSend(selected.id)).toBe(false)
      expect(restarted.uncertain[selected.id]?.messageId).toBe(sent)
      store.edit(selected, 'new draft')
      await store.resolveUncertain(selected, sent)
      expect(store.drafts[selected.id]?.draft.text).toBe('new draft')
      expect(journal.read().size).toBe(0)
    }
  } finally {
    if (original) Object.defineProperty(globalThis, 'localStorage', original)
    else Reflect.deleteProperty(globalThis, 'localStorage')
  }
})

test('failed local recovery storage prevents dispatch but incognito sends bypass storage', async () => {
  for (const incognito of [false, true]) {
    const { selected, client, calls } = fixture(null)
    selected.incognito = incognito
    const sending = sendLocalComposerPrompt(
      client, selected, 'prompt', async () => {}, [], undefined, () => {},
      () => { throw new Error('storage unavailable') },
    )
    if (incognito) expect(await sending).toBeUndefined()
    else await expect(sending).rejects.toThrow('storage unavailable')
    expect(calls.includes('promptWithConfiguration')).toBe(incognito)
  }
})

function interrupted(changeAt: number | null = null) {
  const item = fixture(changeAt)
  Object.assign(item.selected.turns[0]!, { status: 'interrupted', provider_turn_started: true })
  const receipts: string[] = []
  const send = () =>
    sendLocalComposerPrompt(
      item.client,
      item.selected,
      continuePrompt,
      async () => {},
      [],
      undefined,
      () => {},
      (_, id) => receipts.push(id),
      true,
    )
  return { ...item, receipts, send }
}

test('Continue uses a hidden provider prompt and records the direct delivery identity', async () => {
  const item = interrupted()
  const id = await item.send()
  expect(item.receipts).toEqual([id!])
  expect(item.requests.at(-1)).toMatchObject({
    type: 'promptWithConfiguration',
    hidden: true,
    prompt: continuePrompt,
    messageId: id,
  })
})

test('Continue aborts before recording delivery if history changes during attach', async () => {
  for (const changeAt of [1, 2]) {
    const item = interrupted(changeAt)
    await expect(item.send()).rejects.toThrow()
    expect(item.receipts).toEqual([])
    expect(item.calls).not.toContain('promptWithConfiguration')
  }
})

test('Continue needs a confirmed turn and gives queued follow-ups precedence unless stopped manually', () => {
  const { selected } = interrupted()
  const turn = selected.turns[0]!
  expect(continueState(selected)).toBe('ready')
  turn.provider_turn_started = false
  expect(continueState(selected)).toBeUndefined()
  turn.provider_turn_started = true
  turn.status = 'failed'
  expect(continueState(selected)).toBe('ready')
  const queued = { content: 'next', hidden: false } as NonNullable<
    AgentSession['queued_messages']
  >[number]
  selected.queued_messages = [queued]
  expect(continueState(selected)).toBeUndefined()
  Object.assign(turn, { status: 'interrupted', interruption: 'you' })
  expect(continueState(selected)).toBe('ready')
  Object.assign(queued, { hidden: true, content: continuePrompt })
  expect(continueState(selected)).toBe('ready')
  turn.interruption = 'provider'
  expect(continueState(selected)).toBe('queued')
  selected.status = 'working'
  expect(continueState(selected)).toBeUndefined()
})

test('only a partial verdict on this task and generation enables Continue after completion', () => {
  const { selected } = fixture(null)
  selected.turns[0]!.provider_turn_started = true
  const verdict = { session: selected.id, generation: 4, visible: [{ id: 'needs-continuation' }] }
  expect(continueState(selected)).toBeUndefined()
  expect(continueState(selected, verdict)).toBe('ready')
  expect(continueState(selected, { ...verdict, generation: 3 })).toBeUndefined()
  expect(continueState(selected, { ...verdict, session: 'other' })).toBeUndefined()
  expect(continueState(selected, { ...verdict, visible: [{ id: 'aligned' }] })).toBeUndefined()
})

function parkedTask() {
  const item = interrupted()
  item.selected.turns[0]!.interruption = 'you'
  item.selected.queued_messages = [
    { id: 'later', content: 'keep paused', created_at: 1, durable: true },
    {
      id: 'agent',
      content: continuePrompt,
      hidden: true,
      created_at: 2,
      source: { agent: { sentBy: null } },
    },
    {
      id: 'parked',
      content: continuePrompt,
      hidden: true,
      created_at: 3,
      source: 'user',
      configuration: promptConfigurationForSession({ ...item.selected, model: 'original' }),
    },
  ]
  return item
}

test('manual Continue submits only the parked user nudge with its original identity and settings', async () => {
  for (const durable of [false, true]) {
    const item = parkedTask()
    item.selected.queued_messages![2]!.durable = durable
    await item.send()
    expect(item.receipts).toEqual(['parked'])
    expect(item.requests.at(-1)).toMatchObject({
      type: 'promptWithConfiguration',
      messageId: 'parked',
      hidden: true,
      configuration: { provider: 'codex', options: { model: 'original' } },
      presentation: { fromDurableQueue: durable, content: continuePrompt },
    })
  }
})

test('Continue cannot replace a parked message removed or reassigned during runtime attachment', async () => {
  for (const change of [
    { id: 'different' },
    { source: { agent: { sentBy: null } } },
    { hidden: false },
    { configuration: null },
  ]) {
    const item = fixture(2, (task) => ({
      ...task,
      queued_messages: task.queued_messages!.map((message) =>
        message.id === 'parked' ? { ...message, ...change } : message,
      ),
    }))
    Object.assign(item.selected, parkedTask().selected)
    await expect(
      sendLocalComposerPrompt(
        item.client,
        item.selected,
        continuePrompt,
        async () => {},
        [],
        undefined,
        () => {},
        () => {},
        true,
      ),
    ).rejects.toThrow('task changed')
    expect(item.calls).not.toContain('promptWithConfiguration')
  }
})

function undelivered() {
  const item = interrupted()
  const turn = item.selected.turns[0]!
  turn.provider_turn_started = false
  item.selected.messages = [
    {
      id: 'original',
      role: 'user',
      turn_id: turn.id,
      content: 'Annotation 1:\n> example\n\nreview expanded @a b',
      display_content: 'review chip',
      atoms: [{ label: 'chip', payload: 'expanded' }],
      attachments: [
        { path: '/work/a b', mention: 'a b', name: 'a b', is_dir: false, is_image: false },
      ],
      created_at: 1,
      streaming: false,
    },
  ]
  return item
}

test('Continue retries the complete stored prompt with new IDs and renders a single attempt', async () => {
  const item = undelivered()
  const original = item.selected.messages[0]!
  expect(continueState(item.selected)).toBe('ready')
  const id = await item.send()
  const request = item.requests.at(-1) as { type: string; turnId: string }
  expect(request).toMatchObject({
    type: 'promptWithConfiguration',
    prompt: original.content,
    hidden: false,
    messageId: id,
    attachments: original.attachments,
    presentation: {
      content: original.content,
      displayContent: original.display_content,
      atoms: original.atoms,
      fromDurableQueue: false,
    },
  })
  expect(id).not.toBe(original.id)
  expect(request.turnId).not.toBe(original.turn_id)
  expect(item.receipts).toEqual([id!])
  const session = {
    ...item.selected,
    transcript_blocks: [],
    messages: [
      original,
      {
        ...original,
        role: 'assistant' as const,
        id: 'notice',
        content: 'Stopped',
        notice: { type: 'status' as const, kind: 'stopped' as const },
      },
      { ...original, id: id!, turn_id: request.turnId },
    ],
  }
  expect(transcriptRows({ kind: 'legacy', session }).map((row) => row.key)).toEqual([
    'message-' + id,
  ])
  expect(session.messages).toHaveLength(3)
  const window = {
    kind: 'window',
    window: {
      sessionId: session.id,
      turns: session.turns,
      entries: session.messages.map((message) => ({ data: { kind: 'message', message } })),
    },
  } as unknown as SavedTranscript
  expect(transcriptRows(window).map((row) => row.key)).toEqual(['message-' + id])
  session.turns[0]!.provider_turn_started = true
  expect(transcriptRows(window)).toHaveLength(3)
  session.turns[0]!.provider_turn_started = false
  session.messages[2]!.id = 'typed-again'
  expect(transcriptRows({ kind: 'legacy', session })).toHaveLength(3)
})

test('bounded transcript continuation uses the authoritative message even for a skeleton task', async () => {
  const item = undelivered()
  const task = { ...item.selected, turns: [], messages: [] }
  const saved = {
    kind: 'window',
    window: {
      sessionId: task.id,
      turns: item.selected.turns,
      queuedMessages: [],
      sessionHeader: task,
      hasMoreAfter: false,
      entries: [
        {
          data: {
            kind: 'message',
            message: { ...item.selected.messages[0], content: 'Annotation' },
          },
        },
      ],
    },
  } as unknown as Extract<SavedTranscript, { kind: 'window' }>
  const selected = continuationTarget(task, undefined, saved)!
  expect(continueState(selected)).toBe('ready')
  await sendLocalComposerPrompt(
    item.client,
    selected,
    continuePrompt,
    async () => {},
    [],
    undefined,
    () => {},
    () => {},
    true,
  )
  expect(item.requests.at(-1)).toMatchObject({ prompt: item.selected.messages[0]!.content })
  saved.window.hasMoreAfter = true
  expect(continuationTarget(task, undefined, saved)).toBeUndefined()
  expect(continuationTarget(task, { ...item.selected, id: 'other' })).toBeUndefined()
  expect(continuationTarget(task, { ...item.selected, history_generation: 5 })).toBeUndefined()
  expect(continuationTarget(task, item.selected)?.turns).toEqual(item.selected.turns)
})

test('an unconfirmed hidden Continue stays hidden, and an agent delivery cannot be replayed', async () => {
  const item = undelivered()
  const message = item.selected.messages[0]!
  message.hidden = true
  message.content = continuePrompt
  await item.send()
  expect(item.requests.at(-1)).toMatchObject({ hidden: true, prompt: continuePrompt })
  message.sent_by_task = 'another'
  expect(continueState(item.selected)).toBeUndefined()
})

test('a late provider start or a replaced prompt cancels resend before recording the attempt', async () => {
  for (const changeAt of [1, 2]) {
    for (const change of ['started', 'replaced', 'edited']) {
      if (change === 'edited' && changeAt === 1) continue
      const item = fixture(changeAt, (task) => ({
        ...task,
        turns: task.turns.map((turn) => ({ ...turn, provider_turn_started: change === 'started' })),
        messages: task.messages.map((message) => ({
          ...message,
          id: change === 'replaced' ? 'other' : message.id,
          content: change === 'edited' ? 'changed' : message.content,
        })),
      }))
      Object.assign(item.selected, undelivered().selected)
      const receipts: string[] = []
      await expect(
        sendLocalComposerPrompt(
          item.client,
          item.selected,
          continuePrompt,
          async () => {},
          [],
          undefined,
          () => {},
          (_, id) => receipts.push(id),
          true,
        ),
      ).rejects.toThrow()
      expect(item.calls).not.toContain('promptWithConfiguration')
      expect(receipts).toEqual([])
    }
  }
})

test('legacy send controls require a user stop in this task’s current tail', () => {
  const { selected } = parkedTask()
  const task = { ...selected, turns: [], messages: [] }
  const saved = {
    kind: 'window',
    window: { sessionId: task.id, turns: selected.turns, sessionHeader: task, hasMoreAfter: false },
  } as unknown as Extract<SavedTranscript, { kind: 'window' }>
  expect(userStopped(task)).toBe(false)
  expect(userStopped(task, undefined, saved)).toBe(true)
  expect(userStopped(task, { ...selected, id: 'other' }, saved)).toBe(false)
  saved.window.hasMoreAfter = true
  expect(userStopped(task, undefined, saved)).toBe(false)
  expect(userStopped(task, selected)).toBe(true)
  selected.turns.at(-1)!.interruption = 'provider'
  expect(userStopped(task, selected)).toBe(false)
})

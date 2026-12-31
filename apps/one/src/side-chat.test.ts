import { existingCheckoutReply } from './existing-checkout.fixture'
import { expect, test } from 'bun:test'
import type { AgentSession, Command, WakuClient } from '@waku/client'
import { prepareAnnotationSubmission, type AnnotationSubmission } from './annotation-submission'
import { chooseModelTrait, sameModelOwner } from './model-settings'
import { newTask, prepareNewTask } from './new-task'
import {
  claimSidePrompt,
  isSideOpening,
  closeSideChat,
  createSideChat,
  editSideDraft,
  newSideChat,
  ownsSideChat,
  parseSideCommand,
  sendSidePrompt,
  sideModelOptions,
  sideChatTab,
  syncSideChats,
} from './side-chat'
import { openEmployeeTab } from './employee-panel'
import { encodePanelLayout, readPanelLayout } from './panel-layout'
import { loadComposerTarget } from './send-prompt'

function fixture(incognito = true) {
  const parent: AgentSession = {
    ...newTask('repo'),
    model: 'model',
    agent_preset: 'preset',
    auto_route: true,
    workspace: { kind: 'worktree', path: '/work', name: 'work', branch: 'topic' },
    incognito,
  }
  const child = newSideChat(parent)
  const tab = sideChatTab('task', 'host', parent, child, 'Side chat')
  const calls: { command: Command; taskId?: string }[] = []
  const client = {
    connected: true,
    request: async (command: Command, taskId?: string) => {
      const checkout = existingCheckoutReply(command)
      if (checkout) return checkout
      calls.push({ command, taskId })
      if (command.type === 'hydrateSession')
        return { type: 'session', session: command.sessionId === parent.id ? parent : child }
      if (command.type === 'saveTaskState')
        return { type: 'taskStateSaved', sessions: command.sessions }
      if (command.type === 'loadTaskState')
        return { type: 'taskState', projects: [{ id: 'repo', path: '/repo' }] }
      if (command.type === 'attachSession')
        return { type: 'sessionRuntime', runtimeId: 'child-runtime' }
      if (command.type === 'getSettings') return { type: 'settings', settings: {} }
      if (command.type === 'workspace' && command.operation.type === 'discoverSlashCommands')
        return {
          type: 'workspace',
          result: {
            type: 'slashCommands',
            commands: [
              {
                name: 'audit',
                scope: 'Project',
                template: 'Inspect $ARGUMENTS',
                description: '',
                argument_hint: null,
              },
              {
                name: 'check',
                scope: 'Skill',
                template: null,
                description: '',
                argument_hint: null,
              },
            ],
          },
        }
      if (command.type === 'workspace') return { type: 'workspace', result: { type: 'ack' } }
      if (command.type === 'promptWithConfiguration') return { type: 'ack' }
      if (command.type === 'removeSession') return { type: 'ack' }
      throw new Error(command.type)
    },
  } as unknown as WakuClient
  return { parent, child, tab, calls, client }
}
test('side invocation accepts a bare command and a multiline prompt without capturing near matches', () => {
  expect(parseSideCommand(' /side  ')).toEqual({ prompt: null })
  expect(parseSideCommand('/side\t explain\nwhy ')).toEqual({ prompt: 'explain\nwhy' })
  for (const text of ['/sides', '/Side', 'ask /side', '/side: hello'])
    expect(parseSideCommand(text)).toBeNull()
})

test('a bare side chat stays local after hydrating the parent, preserving workspace and privacy', async () => {
  const { parent, calls, client } = fixture()
  parent.provider_session_id = 'old'
  parent.turns = [{ provider_turn_started: true } as AgentSession['turns'][number]]
  const saved = await createSideChat(client, parent, () => true)
  expect(saved).toMatchObject({
    side_chat_of: parent.id,
    project_id: 'repo',
    workspace: parent.workspace,
    provider: parent.provider,
    model: 'model',
    agent_preset: 'preset',
    incognito: true,
    auto_route: false,
    turns: [],
    messages: [],
    queued_messages: [],
    provider_cursor: null,
    provider_session_id: null,
  })
  expect(saved.id).not.toBe(parent.id)
  const tab = sideChatTab('scope', 'daemon', parent, saved, 'Side chat')
  await closeSideChat(client, { ...tab, initial: saved }, () => true)
  expect(calls.map((item) => item.command.type)).toEqual(['hydrateSession'])
})

test('no extra checkout for planned work and no nested, archived or transferred sessions', () => {
  const { parent, child } = fixture()
  expect(newSideChat({ ...parent, workspace: { kind: 'newWorktree' } })).toMatchObject({
    workspace: { kind: 'local' },
    auto_route: true,
  })
  expect(() => newSideChat(child)).toThrow()
  expect(() => newSideChat({ ...parent, archived_at: 1 })).toThrow()
  expect(() =>
    newSideChat({
      ...parent,
      workspace: { kind: 'worktree', path: '/work', name: 'work', adoptedBy: 'next' },
    }),
  ).toThrow()
})

test('stale requests and changed parent links block creation, delivery and deletion', async () => {
  const { parent, child, calls, client, tab } = fixture()
  await expect(createSideChat(client, parent, () => false)).rejects.toThrow()
  await expect(closeSideChat(client, tab, () => false)).rejects.toThrow()
  const original = { ...child }
  child.side_chat_of = 'elsewhere'
  await expect(loadComposerTarget(client, original)).rejects.toThrow()
  await expect(closeSideChat(client, tab, () => true)).rejects.toThrow()
  expect(calls.every((item) => item.command.type === 'hydrateSession')).toBe(true)
  expect(ownsSideChat(parent, { ...original, incognito: false })).toBe(false)
  expect(ownsSideChat(parent, { ...original, boss_managed: true })).toBe(false)
})

test('closing a side chat removes only its verified child on the owning daemon', async () => {
  const { client, child, calls, tab } = fixture()
  await closeSideChat(client, tab, () => true)
  expect(calls).toEqual([
    { command: { type: 'hydrateSession', sessionId: child.id }, taskId: undefined },
    { command: { type: 'removeSession' }, taskId: child.id },
  ])
})

test('prompted chat sends its original draft version once, never after a remount or edit', () => {
  const opening = { version: 3 }
  expect(claimSidePrompt(opening, 3)).toBe(true)
  expect(claimSidePrompt(opening, 3)).toBe(false)
  const edited = { version: 3 }
  expect(claimSidePrompt(edited, 4)).toBe(false)
  expect(claimSidePrompt(edited, 3)).toBe(false)
})

test('restore live side chats from Rust and One layouts without persisting drafts or crossing owners', () => {
  const { parent, child } = fixture()
  parent.incognito = child.incognito = false
  const tab = sideChatTab('task', 'host', parent, child, 'Side chat', false)
  const owner = {
    scope: 'task',
    task: parent.id,
    treeScope: 's',
    storageScope: 's',
    local: true,
    cwd: '/work',
  }
  const encoded = encodePanelLayout(owner, [tab], tab.id, undefined)
  expect(JSON.parse(encoded).surfaces).toEqual([{ side_chat: child.id }])
  for (const raw of [null, encoded]) {
    const read = (restore = tab) =>
      readPanelLayout(
        { getItem: () => raw },
        owner,
        { [parent.id]: JSON.parse(encoded) },
        () => undefined,
        true,
        () => restore,
      )
    expect(read()?.selected).toBe(tab.id)
    expect(read({ ...tab, parent: { ...tab.parent, id: 'other' } })?.tabs).toEqual([])
  }
  expect(
    JSON.parse(
      encodePanelLayout(
        owner,
        [{ ...tab, parent: { ...tab.parent, incognito: true } }],
        tab.id,
        undefined,
      ),
    ).surfaces,
  ).toEqual([])
})

test('catalog arrival replaces the seed, tracks the title and retires only missing or mismatched tabs', () => {
  const { child, tab } = fixture()
  const initial = openEmployeeTab({ tabs: [], selected: {} }, { ...tab, initial: child })
  expect(syncSideChats(initial, 'task', 'host', [], 'Side chat')).toBe(initial)
  const ready = syncSideChats(initial, 'task', 'host', [{ ...child, title: 'Review' }], 'Side chat')
  expect(ready.tabs[0]).toMatchObject({ label: 'Review', initial: undefined })
  expect(syncSideChats(ready, 'task', 'host', [], 'Side chat').tabs).toEqual([])
  expect(syncSideChats(ready, 'task', 'other', [child], 'Side chat').tabs).toEqual([])
})

test.each([true, false])('side delivery respects child checkpoint privacy and uses its own runtime (incognito %s)', async (incognito) => {
  const { child, tab, client, calls, parent } = fixture(incognito)
  const actions: string[] = []
  const owner = {
    current: () => true,
    observe: async () => {
      expect(calls.at(-1)?.command.type).toBe(incognito ? 'attachSession' : 'workspace')
      actions.push('observe')
    },
    record: () => {
      if (incognito) throw new Error('private drafts have no durable receipt')
    },
    queue: async (id: string) => {
      expect(id).toBe(child.id)
      return {
        allowsComposerSend: () => true,
        enqueue: async (task: AgentSession) => {
          actions.push('queue:' + task.id)
          return 'queued'
        },
        enqueueSteer: async (task: AgentSession) => {
          actions.push('steer:' + task.id)
          return 'steered'
        },
      }
    },
  }
  const send = (steer = false) =>
    sendSidePrompt(client, tab, child, 'review', [], steer, undefined, false, owner)
  await send()
  const snapshots = calls.flatMap(({ command }) =>
    command.type === 'workspace' && command.operation.type === 'captureTurnStart'
      ? [command.operation] : [])
  expect(snapshots).toEqual(incognito ? [] : [
    expect.objectContaining({ cwd: '/work', session_id: child.id }),
  ])
  expect(calls.at(-1)).toMatchObject({
    taskId: child.id,
    command: { type: 'promptWithConfiguration', prompt: 'review' },
  })
  child.status = 'working'
  await send()
  await send(true)
  expect(actions).toEqual(['observe', 'queue:' + child.id, 'steer:' + child.id])
  expect(calls.some((call) => call.taskId === parent.id)).toBe(false)
})

test('draft rename and Fast mode survive first turn preparation and stale edits cannot overwrite a saved child', () => {
  const { parent, child, tab } = fixture()
  const initial = { ...tab, initial: child }
  const state = openEmployeeTab({ tabs: [], selected: {} }, initial)
  const renamed = editSideDraft(initial, { title: 'Audit' })(state).tabs[0]
  if (renamed?.kind !== 'sideChat') throw new Error('Expected side tab')
  expect(renamed.label).toBe('Audit')
  const fast = editSideDraft(renamed, { service_tier: 'fast' })
  const updated = fast({ ...state, tabs: [renamed] })
  const row = updated.tabs[0]
  if (row?.kind !== 'sideChat' || !row.initial) throw new Error('Expected a draft')
  expect(prepareNewTask(row.initial, 'review').task).toMatchObject({
    title: 'Audit',
    service_tier: 'fast',
    side_chat_of: parent.id,
  })
  const saved = syncSideChats(updated, 'task', 'host', [child], 'Side chat')
  expect(fast(saved)).toEqual(saved)
  expect(child.title).toBe('New task')
})

test('first side prompt persists a started child and recovers the same IDs after a dropped save reply', async () => {
  const { parent, child, tab, client, calls } = fixture()
  let stored: AgentSession | undefined
  const saves: AgentSession[] = []
  const prompts: Command[] = []
  const server = {
    connected: true,
    request: async (command: Command, id?: string) => {
      if (command.type === 'loadTaskState')
        return {
          type: 'taskState',
          projects: [{ id: 'repo', path: '/repo' }],
          sessions: [parent, ...(stored ? [stored] : [])],
        }
      if (command.type === 'saveTaskState') {
        const row = command.sessions[0]!
        if (!row.messages.length && !row.turns.length)
          return { type: 'taskStateSaved', sessions: [] }
        stored = row
        saves.push(row)
        throw new Error('lost save reply')
      }
      if (command.type === 'hydrateSession' && command.sessionId === child.id)
        return { type: 'session', session: stored }
      if (command.type === 'promptWithConfiguration') {
        expect(id).toBe(child.id)
        prompts.push(command)
        return { type: 'ack' }
      }
      return client.request(command, id)
    },
  } as unknown as WakuClient
  let draft: typeof tab = { ...tab, initial: child }
  const send = (text: string) =>
    sendSidePrompt(server, draft, child, text, [], false, undefined, false, {
      current: () => true,
      prepare: async (task) => ({ task, projectPath: '/repo' }),
      observe: async () => {},
      queue: async () => {
        throw new Error('initial prompt must not be queued')
      },
      record: () => {
        throw new Error('private drafts have no durable receipt')
      },
    })
  await expect(send('/audit changes')).rejects.toThrow('lost save reply')
  expect(prompts).toEqual([])
  const tabs = syncSideChats(
    openEmployeeTab({ tabs: [], selected: {} }, draft),
    'task',
    'host',
    [stored!],
    'Side chat',
  )
  const updated = tabs.tabs[0]
  if (updated?.kind !== 'sideChat' || updated.initial) throw new Error('Expected catalog handoff')
  draft = updated
  await expect(send('different')).rejects.toThrow('first side chat prompt')
  await send('/audit changes')
  expect(saves).toHaveLength(1)
  expect(calls.filter(({ command }) => command.type === 'getSettings')).toHaveLength(1)
  expect(stored).toMatchObject({
    side_chat_of: parent.id,
    messages: [{ content: 'Inspect changes', display_content: '/audit changes' }],
    turns: [{ provider_turn_started: false }],
  })
  expect(prompts).toMatchObject([
    { messageId: stored!.messages[0]!.id, turnId: stored!.turns[0]!.id, prompt: 'Inspect changes' },
  ])
})

test('the original /side argument stays plain text across remount and retry until edited', () => {
  const opening = { version: 1 }
  const text = parseSideCommand('/side /rename example')!.prompt
  expect(text).toBe('/rename example')
  expect(claimSidePrompt(opening, 1)).toBe(true)
  expect(isSideOpening(opening, 1)).toBe(true)
  expect(claimSidePrompt(opening, 1)).toBe(false)
  expect(isSideOpening(opening, 1)).toBe(true)
  expect(isSideOpening(opening, 2)).toBe(false)
  expect(isSideOpening(undefined, 1)).toBe(false)
})

test('side chats expand project commands and skills in the child checkout for direct, queued and steering messages', async () => {
  const { client, child, tab, calls } = fixture()
  const queued: Array<AnnotationSubmission | undefined> = []
  const send = (text: string, steer = false, annotations?: AnnotationSubmission) =>
    sendSidePrompt(client, tab, child, text, [], steer, annotations, false, {
      cwd: '/repo',
      current: () => true,
      observe: async () => {},
      record: () => {},
      queue: async () => ({
        allowsComposerSend: () => true,
        enqueue: async (_task, _text, _files, info) => {
          queued.push(info)
          return 'queued'
        },
        enqueueSteer: async (_task, _text, _files, info) => {
          queued.push(info)
          return 'steer'
        },
      }),
    })
  await send('/audit files')
  expect(calls.at(-1)?.command).toMatchObject({
    type: 'promptWithConfiguration',
    prompt: 'Inspect files',
    presentation: { displayContent: '/audit files' },
  })
  expect(calls.find(({ command }) => command.type === 'workspace')?.command).toMatchObject({
    operation: { type: 'discoverSlashCommands', provider: child.provider, project_root: '/work' },
  })
  child.status = 'working'
  await send('/audit changes')
  await send('/audit changes', true)
  await send('/check files', true)
  const note = prepareAnnotationSubmission(
    [
      {
        id: 1,
        message_id: 'm',
        spans: [{ row: 'r', index: 0, start: 0, end: 4, text: 'code', block_break: false }],
      },
    ],
    '/audit code',
  )
  await send('/audit code', true, note)
  expect(queued).toMatchObject([
    { providerBody: 'Inspect changes', bubble: '/audit changes' },
    { providerBody: '/audit changes' },
    { providerBody: '$check files' },
    { providerBody: 'Inspect code', providerPrefix: note.providerPrefix, bubble: note.bubble },
  ])
})

test('catalog discovery cannot send to a side chat moved to another parent', async () => {
  const { child, tab, client, calls } = fixture()
  const server = {
    connected: true,
    async request(command: Command) {
      if (command.type === 'getSettings') child.side_chat_of = 'other'
      return client.request(command)
    },
  } as unknown as WakuClient
  await expect(
    sendSidePrompt(server, tab, child, '/audit code', [], false, undefined, false, {
      current: () => true,
      observe: async () => {},
      record: () => {},
      queue: async () => ({
        allowsComposerSend: () => true,
        enqueue: async () => {
          throw new Error('unexpected queue')
        },
        enqueueSteer: async () => {
          throw new Error('unexpected steer')
        },
      }),
    }),
  ).rejects.toThrow('side chat changed')
  expect(calls.some(({ command }) => command.type === 'promptWithConfiguration')).toBe(false)
})

test('side model choices preserve the parent, panel ownership, access and inherited checkout', () => {
  const { child, tab, parent } = fixture()
  const draft = { ...tab, initial: child }
  const before = openEmployeeTab({ tabs: [], selected: {} }, draft)
  const changes = sideModelOptions({
    ...newTask('another', 'claude'),
    title: 'Another',
    model: 'beta',
    reasoning_effort: 'high',
    service_tier: 'fast',
    context_window: 'long',
    agent_preset: 'review',
    auto_route: false,
    runtime_mode: 'fullAccess',
  })
  const next = editSideDraft(draft, changes)(before).tabs[0]
  if (next?.kind !== 'sideChat' || !next.initial) throw new Error('Expected a panel draft')
  expect(prepareNewTask(next.initial, 'inspect').task).toMatchObject({
    id: child.id,
    title: child.title,
    project_id: parent.project_id,
    side_chat_of: parent.id,
    incognito: true,
    workspace: parent.workspace,
    runtime_mode: child.runtime_mode,
    model: 'beta',
    provider: 'claude',
    reasoning_effort: 'high',
    context_window: 'long',
    agent_preset: 'review',
    service_tier: 'fast',
    auto_route: false,
  })
  expect(parent.model).toBe('model')
  expect(child.model).toBe('model')
})

test('pending model changes cannot cross a panel owner or privacy boundary', async () => {
  const { child, client } = fixture()
  const task = { ...child }
  expect(sameModelOwner(task, child)).toBe(true)
  for (const changed of [
    { side_chat_of: null },
    { side_chat_of: 'another' },
    { incognito: false },
    { boss_managed: true },
    { project_id: 'elsewhere' },
  ])
    expect(sameModelOwner(task, { ...child, ...changed })).toBe(false)
  child.side_chat_of = 'other'
  let saved = false
  await expect(
    chooseModelTrait(
      {
        task,
        client,
        draft: false,
        cwd: '/work',
        current: () => true,
        observe: async () => {},
        notify: () => {},
        saveModelOptions: async () => {
          saved = true
        },
      },
      'reasoning_effort',
      'high',
    ),
  ).rejects.toThrow('Task settings changed')
  expect(saved).toBe(false)
})

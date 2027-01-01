import { expect, test } from 'bun:test'
import type { AgentSession, WakuClient } from '@waku/client'
import { projectDisplayNames } from './project-display-names'
import { newTask } from './new-task'
import {
  projectOptions,
  filterProjects,
  starProject,
  switchTaskProject,
  type ProjectSource,
} from './project-switch'
import { retargetDraft, transferProjectDraft, withDraftProjectSwitch } from './project-draft'
import { createComposerDraftStore } from './composer-draft-store'
import { composerDraftTarget } from './composer-drafts'
import { withWorkspaceUse } from './workspace-use'

const project = (id: string, created_at = 0, starred = false) => ({
  id,
  name: id,
  path: '/Users/me/' + id,
  created_at,
  temporary: false,
  starred,
})
const yes = () => true
function fixture(same = true) {
  const task = { ...newTask('one'), detail_loaded: true, metadata_revision: 2 }
  const projects = [project('one'), project('two')]
  const calls: any[] = []
  const client = {
    connected: true,
    request: async (command: any) => {
      calls.push(command)
      switch (command.type) {
        case 'workspace':
          return {
            type: 'workspace',
            result: { type: 'gitCommonDir', dir: same ? 'shared' : command.operation.cwd },
          }
        case 'loadTaskState':
          return { type: 'taskState', projects, sessions: [task] }
        case 'attachSession':
          return { type: 'sessionRuntime', runtimeId: 'old', supportsSteer: true }
        case 'hydrateSession':
          return { type: 'session', session: task }
        case 'saveTaskState':
          return { type: 'taskStateSaved', sessions: command.sessions }
        default:
          return { type: 'ack' }
      }
    },
  } as unknown as WakuClient
  const source: ProjectSource = {
    client,
    projects,
    sessions: [task],
    current: yes,
    refresh: () => calls.push({ type: 'refresh' }),
  }
  const target = projectOptions([source], client, 'one', false)[1]!
  return { task, client, source, target, calls }
}

test('picker promotes starred, current and recent projects and scopes started tasks by client', () => {
  const { client, source } = fixture()
  source.projectlessRoot = '/tmp/private'
  source.projects = [
    ...source.projects,
    project('favorite', 1, true),
    project('recent'),
    { ...project('hidden'), path: '/tmp/private/session' },
  ]
  source.sessions = [
    { project_id: 'two', created_at: 10 },
    { project_id: 'recent', created_at: 15 },
  ]
  const remote = {
    ...source,
    client: fixture().client,
    host: { id: 'host', identity: {}, name: 'host' },
    projects: [project('one')],
  }
  const rows = projectOptions([remote, source], client, 'one', false)
  expect(rows.map((r) => r.project.name)).toEqual(['favorite', 'one', 'recent', 'two'])
  expect(filterProjects(rows, '  REC  ~/re ').map((r) => r.project.name)).toEqual(['recent'])
  expect(
    new Set(projectOptions([remote, source], client, 'one', true).map((row) => row.key)).size,
  ).toBe(5)
})

test('the project picker distinguishes identical names without rewriting the target', async () => {
  const { source, client, task, calls } = fixture()
  const remote = {
    ...source,
    client: fixture().client,
    host: { id: 'ssh', identity: {}, name: 'server' },
    projects: [{ ...project('two'), path: '/srv/server/two' }],
  }
  source.projectName = remote.projectName = projectDisplayNames(
    [source, { hostId: 'ssh', projects: remote.projects }],
    'en',
  )
  const rows = projectOptions([source, remote], client, task.project_id, true)
  expect(filterProjects(rows, 'server/two').map((row) => row.source)).toEqual([remote])
  const local = filterProjects(rows, 'me/two')[0]!
  expect(local.project.name).toBe('two')
  await switchTaskProject(client, task, local, false, yes)
  expect(calls.at(-3).sessions[0]).toMatchObject({
    project_id: 'two',
    messages: [{ content: 'Moved to me/two' }],
  })
  await starProject(local)
  expect(calls.at(-2).projects[0]).toMatchObject({ name: 'two', starred: true })
})

test('starring refreshes the project and refuses a replaced host', async () => {
  const { calls, target } = fixture()
  expect(await starProject(target)).toBe(true)
  expect(calls[1]).toMatchObject({ projects: [{ id: 'two', starred: true }], sessions: [] })
  target.source.current = () => false
  await expect(starProject(target)).rejects.toThrow('project changed')
  expect(calls.filter((c) => c.type === 'saveTaskState')).toHaveLength(1)
})

test('same repository switches the checkout and closes an idle runtime after save', async () => {
  const { client, task, calls, target } = fixture()
  await expect(switchTaskProject(client, task, target, false, yes)).resolves.toBe('moved')
  expect(calls.slice(-3).map((c) => c.type)).toEqual(['saveTaskState', 'closeSession', 'refresh'])
  expect(calls.at(-3).sessions[0]).toMatchObject({
    project_id: 'two',
    workspace: { kind: 'local' },
    workspace_move: { projectSwitch: true, crossRepo: false },
    messages: [{ notice: { kind: 'projectSwitched' } }],
  })
})

test('cross repository moves wait for confirmation and steer a running provider privately', async () => {
  const { client, task, calls, target } = fixture(false)
  task.turns = [{ id: 'turn', status: 'running' } as AgentSession['turns'][number]]
  await expect(switchTaskProject(client, task, target, false, yes)).resolves.toBe('confirm')
  expect(calls.map((c) => c.type)).toEqual(['workspace', 'workspace'])
  await switchTaskProject(client, task, target, true, yes)
  expect(calls.at(-2)).toMatchObject({
    type: 'steer',
    hidden: true,
    prompt: expect.stringContaining('different repository'),
  })
  expect(calls.some((c) => c.type === 'closeSession')).toBe(false)
})

test('a busy checkout, changed revision or different daemon cannot move a task', async () => {
  const { client, task, calls, target } = fixture()
  await withWorkspaceUse(task.id, async () => {
    await expect(switchTaskProject(client, task, target, true, yes)).rejects.toThrow(
      'Another operation',
    )
  })
  await expect(
    switchTaskProject(client, { ...task, metadata_revision: 1 }, target, true, yes),
  ).rejects.toThrow('checkout changed')
  await expect(switchTaskProject(fixture().client, task, target, true, yes)).rejects.toThrow(
    'no longer available',
  )
  expect(calls.some((c) => c.type === 'saveTaskState')).toBe(false)
})

async function drafts(fail = false) {
  const writes: unknown[] = []
  const store = createComposerDraftStore({
    request: async (command: { type: string }) => {
      if (command.type === 'getSettings')
        return { type: 'settings', settings: { composer_drafts_experiment_enabled: true } }
      if (command.type === 'loadComposerDrafts') return { type: 'composerDrafts', drafts: {} }
      writes.push(command)
      if (fail) throw new Error('offline')
      return { type: 'ack' }
    },
  } as unknown as WakuClient)
  await store.load()
  return { store, writes }
}

test('draft moves preserve provider choices, reset branch intent and leave occupied destinations intact', async () => {
  const { store } = await drafts()
  const task = {
    ...newTask('one'),
    model: 'test',
    workspace: { kind: 'newWorktree' as const, baseBranch: 'old' },
  }
  const next = retargetDraft(task, 'two', true)
  expect(next.workspace).toEqual({ kind: 'newWorktree' })
  expect(next.model).toBe('test')
  expect(retargetDraft(task, 'two', false).workspace).toEqual({ kind: 'local' })
  const from = composerDraftTarget(task, 'one'),
    to = composerDraftTarget(next, 'two')
  store.edit(from, 'original')
  store.edit(to, 'occupied')
  expect(await transferProjectDraft(store, task, store, next, yes, yes)).toBe(false)
  expect(store.drafts[to.id]?.draft.text).toBe('occupied')
  store.edit(to, '')
  expect(await transferProjectDraft(store, task, store, next, yes, yes)).toBe(true)
  expect(store.drafts[to.id]?.draft.text).toBe('original')
  expect(store.drafts[from.id]?.draft.text).toBe('')
})
test('destination save failure or navigation cannot clear the original draft', async () => {
  const { store } = await drafts()
  const task = newTask('one'),
    next = retargetDraft(task, 'two', false)
  store.edit(composerDraftTarget(task, 'one'), 'original')
  for (const fail of [true, false]) {
    const destination = await drafts(fail)
    await expect(
      transferProjectDraft(store, task, destination.store, next, yes, () => false),
    ).rejects.toThrow()
    expect(store.drafts['new:one']?.draft.text).toBe('original')
  }
})
test('private drafts stay private across hosts', async () => {
  const source = await drafts(),
    destination = await drafts()
  const task = { ...newTask('one'), incognito: true }
  const next = { ...retargetDraft(task, 'two', false), id: 'private' }
  source.store.edit(composerDraftTarget(task, 'one'), 'private')
  await expect(
    transferProjectDraft(
      source.store,
      task,
      destination.store,
      { ...next, incognito: false },
      yes,
      yes,
    ),
  ).rejects.toThrow('incognito')
  await transferProjectDraft(source.store, task, destination.store, next, yes, yes)
  expect(destination.store.drafts['new-private:two:private']?.draft.text).toBe('private')
  expect([...source.writes, ...destination.writes]).toEqual([])
})

test('greeting and footer cannot transfer the same draft twice, and failed transfers unlock', async () => {
  const { store } = await drafts()
  const other = await drafts()
  const task = newTask('one')
  const actions: string[] = []
  const change = (name: string) => async () => {
    actions.push(name)
  }
  const first = withDraftProjectSwitch(store, task, async () => {
    actions.push('greeting')
    await withDraftProjectSwitch(store, newTask('one'), change('footer'))
    await withDraftProjectSwitch(other.store, task, change('remote'))
    throw new Error('offline')
  })
  await expect(first).rejects.toThrow('offline')
  await withDraftProjectSwitch(store, task, change('retry'))
  expect(actions).toEqual(['greeting', 'remote', 'retry'])
})

test('lost move replies recover only this move and notify only its original runtime and turn', async () => {
  for (const scenario of [
    'idle',
    'running',
    'next turn',
    'new runtime',
    'later move',
    'projected',
    'wrong revision',
    'changed history',
    'replaced host',
  ]) {
    const { client, source, task, target, calls } = fixture()
    if (scenario !== 'idle') {
      task.turns = [{ id: 'original', status: 'running' } as AgentSession['turns'][number]]
    }
    const request = client.request.bind(client)
    let persisted: AgentSession | undefined
    client.request = async (...args) => {
      const response = await request(...args)
      if (response.type === 'taskStateSaved') {
        persisted = structuredClone(response.sessions[0])
        if (scenario === 'replaced host') source.current = () => false
        if (scenario === 'next turn') persisted.turns[0].id = 'replacement'
        if (scenario === 'projected' || scenario === 'wrong revision') {
          persisted.messages.at(-1)!.id = 'daemon-notice'
          persisted.metadata_revision = task.metadata_revision + (scenario === 'projected' ? 1 : 2)
        }
        if (scenario === 'changed history') persisted.history_generation = 1
        if (scenario === 'later move')
          persisted.messages.push({ ...persisted.messages.at(-1)!, id: 'other-move' })
        throw new Error('lost move reply')
      }
      if (persisted && response.type === 'session') return { ...response, session: persisted }
      if (persisted && response.type === 'sessionRuntime' && scenario === 'new runtime')
        return { ...response, runtimeId: 'replacement' }
      return response
    }
    const move = switchTaskProject(client, task, target, false, yes)
    if (['later move', 'replaced host', 'wrong revision', 'changed history'].includes(scenario))
      await expect(move).rejects.toThrow('lost move reply')
    else await expect(move).resolves.toBe('moved')
    const count = (type: string) => calls.filter((command) => command.type === type).length
    expect(count('saveTaskState')).toBe(1)
    expect(count('refresh')).toBe(scenario === 'replaced host' ? 0 : 1)
    expect(count('steer')).toBe(scenario === 'running' || scenario === 'projected' ? 1 : 0)
    expect(count('closeSession')).toBe(scenario === 'idle' ? 1 : 0)
  }
})

import { expect, test } from 'bun:test'
import type { Command, WakuClient } from '@waku/client'
import { activateLocalDraft, newTask, prepareNewTask } from './new-task'
import { startRemoteTask } from './remote-new-task'

function fixture() {
  const prepared = { ...prepareNewTask(newTask('p'), 'hello'), expectedProjectPath: '/repo' }
  const catalog = {
    type: 'taskState',
    projects: [{ id: 'p', path: '/repo', kind: null as string | null }],
    sessions: [] as (typeof prepared.task)[],
  }
  const calls: string[] = []
  const client = {
    connected: true,
    async request(command: Command) {
      calls.push(command.type)
      switch (command.type) {
        case 'loadTaskState':
          return catalog
        case 'saveTaskState':
          catalog.sessions = command.sessions
          throw new Error('lost reply')
        case 'getSettings':
          return { type: 'settings', settings: {} }
        case 'workspace':
          catalog.projects = []
          return { type: 'workspace', result: { type: 'slashCommands', commands: [] } }
        default:
          throw new Error(command.type)
      }
    },
  } as unknown as WakuClient
  const claim = () => {
    calls.push('claim')
  }
  const activate = (retry = false, check = () => {}) =>
    activateLocalDraft(client, prepared, retry, check, claim)
  return { activate, calls, catalog, client, prepared, claim }
}

test('draft activation refuses stale projects and collisions before claiming the first turn', async () => {
  for (const change of ['missing', 'moved', 'friends', 'collision', 'disconnected']) {
    const { activate, calls, catalog, prepared } = fixture()
    if (change === 'missing') catalog.projects = []
    if (change === 'moved') catalog.projects[0]!.path = '/new'
    if (change === 'friends') catalog.projects[0]!.kind = 'friends'
    if (change === 'collision') catalog.sessions.push(prepared.task)
    await expect(
      activate(false, () => {
        if (change === 'disconnected' && calls.length) throw new Error('stale')
      }),
    ).rejects.toThrow()
    expect(calls).toEqual(['loadTaskState'])
  }
})

test('retry after a lost save reply never writes over an existing first turn', async () => {
  const { activate, calls, catalog, prepared } = fixture()
  await expect(activate()).rejects.toThrow('lost reply')
  catalog.sessions[0] = { ...prepared.task, title: 'Renamed elsewhere' }
  await activate(true)
  expect(catalog.sessions[0]?.title).toBe('Renamed elsewhere')
  expect(calls).toEqual(['loadTaskState', 'claim', 'saveTaskState', 'loadTaskState'])
  catalog.sessions[0]!.project_id = 'another'
  await expect(activate(true)).rejects.toThrow('already exists')
  expect(calls.filter((type) => type === 'saveTaskState')).toHaveLength(1)
})

test('remote command resolution cannot claim a task in a project removed during discovery', async () => {
  const { client, claim, calls } = fixture()
  await expect(
    startRemoteTask(
      client,
      () => true,
      newTask('p'),
      '/repo',
      '/review changes',
      [],
      undefined,
      claim,
    ),
  ).rejects.toThrow('remote project or task changed')
  expect(calls).toEqual(['loadTaskState', 'getSettings', 'workspace', 'loadTaskState'])
})

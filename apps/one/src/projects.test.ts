import { expect, test } from 'bun:test'
import type { Project, WakuClient } from '@waku/client'
import { pickProjectFolder, newProject } from './projects'

function fixture(projects: Project[] = [], beforeReply?: (type: string) => void) {
  const calls: string[] = []
  const saved: Project[] = []
  const listeners = new Set<(state: 'connected' | 'disconnected') => void>()
  const client = {
    connected: true,
    subscribeConnectionState(listener: (state: 'connected' | 'disconnected') => void) {
      listeners.add(listener)
      listener('connected')
      return () => listeners.delete(listener)
    },
    async request(command: { type: string; projects?: Project[] }) {
      calls.push(command.type)
      beforeReply?.(command.type)
      if (command.type === 'loadTaskState') return { type: 'taskState', projects, sessions: [] }
      if (command.type !== 'saveTaskState') throw new Error('Unexpected command')
      saved.push(...command.projects!)
      return { type: 'taskStateSaved' }
    },
  } as unknown as WakuClient
  return { client, calls, saved, listeners }
}

const folder = { path: '/workspace/A project', bookmark: [0, 128, 255] }

test('native selection preserves the Finder bookmark and the purpose of the folder', async () => {
  for (const mode of ['project', 'task', 'incognito'] as const) {
    const { client, saved, listeners } = fixture()
    const result = await pickProjectFolder(
      client,
      mode,
      async () => folder,
      () => true,
    )
    expect(result).toMatchObject({ ...folder, name: 'A project', temporary: mode !== 'project' })
    expect(saved).toEqual([result!])
    expect(listeners.size).toBe(0)
  }
})

test('an existing project keeps its identity and settings even when picked for one task', async () => {
  const project = { ...newProject(folder.path), starred: true, bookmark: [42] }
  const { client, calls } = fixture([project])
  expect(
    await pickProjectFolder(
      client,
      'task',
      async () => folder,
      () => true,
    ),
  ).toEqual(project)
  expect(calls).toEqual(['loadTaskState'])
})

test('cancelling the sheet or reconnecting before selection never registers a folder', async () => {
  const { client, calls, listeners } = fixture()
  expect(
    await pickProjectFolder(
      client,
      'project',
      async () => null,
      () => true,
    ),
  ).toBeNull()
  expect(
    await pickProjectFolder(
      client,
      'project',
      async () => {
        for (const listener of listeners) {
          listener('disconnected')
          listener('connected')
        }
        return folder
      },
      () => true,
    ),
  ).toBeNull()
  expect(calls).toEqual([])
  expect(listeners.size).toBe(0)
})

test('a stale catalog cannot save a folder and a late save cannot select a draft', async () => {
  for (const stage of ['loadTaskState', 'saveTaskState']) {
    let active = true
    const { client, saved } = fixture([], (type) => {
      if (type === stage) active = false
    })
    expect(
      await pickProjectFolder(
        client,
        'project',
        async () => folder,
        () => active,
      ),
    ).toBeNull()
    expect(saved.length).toBe(stage === 'saveTaskState' ? 1 : 0)
  }
})

test('a folder can be saved without a bookmark and panel failures release the listener', async () => {
  const { client, listeners, saved } = fixture()
  await expect(
    pickProjectFolder(
      client,
      'project',
      async () => {
        throw new Error('unavailable')
      },
      () => true,
    ),
  ).rejects.toThrow('unavailable')
  expect(listeners.size).toBe(0)
  await pickProjectFolder(
    client,
    'project',
    async () => ({ path: folder.path }),
    () => true,
  )
  expect(saved[0]?.path).toBe(folder.path)
  expect(saved[0]?.bookmark).toBeUndefined()
})

test('folder selection recovers its bookmark after reply loss only while the picker still owns it', async () => {
  for (const stage of ['current', 'save', 'readback']) {
    let active = true
    const catalog: Project[] = []
    const { client, calls, saved, listeners } = fixture(catalog)
    const request = client.request.bind(client)
    client.request = async (...args) => {
      const response = await request(...args)
      if (args[0].type === 'saveTaskState') {
        catalog.push({ ...saved[0], name: 'Registered by daemon' })
        if (stage === 'save') active = false
        throw new Error('reply lost')
      }
      if (saved.length && stage === 'readback') active = false
      return response
    }
    const project = await pickProjectFolder(
      client,
      'task',
      async () => folder,
      () => active,
    )
    if (stage === 'current')
      expect(project).toMatchObject({ ...folder, temporary: true, name: 'Registered by daemon' })
    else expect(project).toBeNull()
    expect(saved).toHaveLength(1)
    expect(calls).toEqual(
      stage === 'save'
        ? ['loadTaskState', 'saveTaskState']
        : ['loadTaskState', 'saveTaskState', 'loadTaskState'],
    )
    expect(listeners.size).toBe(0)
  }
})

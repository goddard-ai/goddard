import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { createProjectlessProject, isProjectlessPath } from './projectless'

test('legacy daemon homes, dated folders and new projectless paths stay out of ordinary projects', () => {
  const root = '/home/alec/.goddard/projects'
  for (const directory of ['.goddard', '.waku']) {
    for (const suffix of ['', '/projects', '/projects/abc', '/2025-12-21', '/2025-12-21/session'])
      expect(isProjectlessPath('/home/alec/' + directory + suffix, root)).toBe(true)
    for (const suffix of ['/projectsite', '/2025-12-21-test', '/2025-1-01', '/dev/2025-01-01'])
      expect(isProjectlessPath('/home/alec/' + directory + suffix, root)).toBe(false)
  }
  expect(isProjectlessPath('/home/other/.waku/projects/task', root)).toBe(false)
  expect(isProjectlessPath('C:/home/.waku/2025-01-01/task', 'C:/home/.goddard/projects/')).toBe(
    true,
  )
})

test('a replacement connection stops projectless registration at each daemon boundary', async () => {
  const operations = ['workspace', 'loadTaskState', 'saveTaskState']
  for (const stop of [...operations, 'never']) {
    let current = true
    const calls: string[] = []
    const client = {
      async request({ type }: { type: string }) {
        calls.push(type)
        if (stop === type) current = false
        if (type === 'workspace')
          return { type, result: { type: 'projectlessWorkspace', cwd: '/old/workspace' } }
        if (type === 'loadTaskState') return { type: 'taskState', sessions: [], projects: [] }
        return { type: 'taskStateSaved' }
      },
    } as unknown as WakuClient
    const project = await createProjectlessProject(client, () => current)
    expect(calls).toEqual(
      stop === 'never' ? operations : operations.slice(0, operations.indexOf(stop) + 1),
    )
    if (stop === 'never') expect(project?.path).toBe('/old/workspace')
    else expect(project).toBeUndefined()
  }
})

test('a late registration failure only reaches the workspace that requested it', async () => {
  for (const replaced of [true, false]) {
    let current = true
    const client = {
      async request({ type }: { type: string }) {
        if (type === 'workspace')
          return { type, result: { type: 'projectlessWorkspace', cwd: '/old/workspace' } }
        if (type === 'loadTaskState') return { type: 'taskState', sessions: [], projects: [] }
        current = !replaced
        throw new Error('registration failed')
      },
    } as unknown as WakuClient
    const result = createProjectlessProject(client, () => current)
    if (replaced) expect(await result).toBeUndefined()
    else await expect(result).rejects.toThrow('registration failed')
  }
})

test('lost projectless save replies require both the original project ID and workspace path', async () => {
  for (const mismatch of ['id', 'path', 'disconnected', 'none']) {
    let saved: { id: string; path: string } | undefined
    let current = true
    const calls: string[] = []
    const client = {
      async request(command: { type: string; projects?: { id: string; path: string }[] }) {
        calls.push(command.type)
        if (command.type === 'workspace')
          return { type: 'workspace', result: { type: 'projectlessWorkspace', cwd: '/new/chat' } }
        if (command.type === 'saveTaskState') {
          saved = command.projects![0]
          throw new Error('lost reply')
        }
        if (!saved) return { type: 'taskState', sessions: [], projects: [] }
        if (mismatch === 'disconnected') current = false
        const project = { ...saved, name: 'Saved by daemon' }
        if (mismatch === 'id') project.id = 'another-id'
        if (mismatch === 'path') project.path = '/other/chat'
        return { type: 'taskState', sessions: [], projects: [project] }
      },
    } as unknown as WakuClient
    const result = createProjectlessProject(client, () => current)
    if (mismatch === 'none') expect((await result)?.name).toBe('Saved by daemon')
    else if (mismatch === 'disconnected') expect(await result).toBeUndefined()
    else await expect(result).rejects.toThrow('lost reply')
    expect(calls).toEqual(['workspace', 'loadTaskState', 'saveTaskState', 'loadTaskState'])
  }
})

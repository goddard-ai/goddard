import { expect, test } from 'bun:test'
import type { AgentSession, Project, WakuClient } from '@waku/client'
import { newTask } from './new-task'
import { newProject } from './projects'
import {
  ProjectPathInUse,
  inspectProjectFolder,
  remapWorktree,
  relocateProject,
  scanProjectFolders,
  type ProjectFiles,
} from './project-location'
import { withWorkspaceUse } from './workspace-use'

const project = { ...newProject('/home/repo'), bookmark: [9] }
const checkout = '/home/worktrees/repo/topic/repo'
const moved = '/new/repo'
const files: ProjectFiles = {
  directory: (path) => path.startsWith('/new/'),
  bookmark: () => [42],
  resolve: () => moved,
}

function fixture() {
  const task: AgentSession = {
    ...newTask(project.id),
    workspace: { kind: 'worktree', name: 'topic', path: checkout, baseBranch: 'main' },
  }
  const catalog = {
    type: 'taskState',
    projects: [project] as Project[],
    sessions: [task],
    projectlessRoot: '/scratch',
  }
  const calls: string[] = []
  let repairs: string[] = []
  const client = {
    connected: true,
    async request(command: {
      type: string
      operation?: { type: string; paths: string[] }
      projects: Project[]
      sessions: AgentSession[]
    }) {
      calls.push(command.operation?.type ?? command.type)
      if (command.type === 'loadTaskState') return structuredClone(catalog)
      if (command.type === 'hydrateSession')
        return { type: 'session', session: structuredClone(task) }
      if (command.type === 'saveTaskState') {
        for (const next of command.projects)
          catalog.projects = catalog.projects.map((row) => (row.id === next.id ? next : row))
        if (command.sessions.length) catalog.sessions = command.sessions
        return { type: 'taskStateSaved' }
      }
      if (command.operation?.type === 'repairWorktrees') {
        repairs = command.operation.paths
        return { type: 'workspace', result: { type: 'ack' } }
      }
      throw new Error('unexpected request')
    },
  } as unknown as WakuClient
  return { client, catalog, task, calls, repairs: () => repairs }
}

test('project suffixes are stripped from both worktree repair roots', () => {
  expect(remapWorktree('/home/repo/sub', '/new/repo/sub', checkout + '/sub')).toEqual({
    path: '/new/worktrees/repo/topic/repo/sub',
    root: '/new/worktrees/repo/topic/repo',
    previousRoot: checkout,
  })
  expect(remapWorktree(project.path, '/home/renamed', checkout)?.path).toBe(checkout)
  for (const path of ['/tmp/unrelated', '/home/worktrees/../repo', '/home/worktrees', 'relative'])
    expect(remapWorktree(project.path, moved, path)).toBeNull()
})

test('bookmark resolution is a fallback for a missing folder', () => {
  expect(inspectProjectFolder(project, files)).toEqual({ kind: 'moved', path: moved })
  expect(inspectProjectFolder({ ...project, bookmark: null }, files)).toEqual({ kind: 'missing' })
  expect(inspectProjectFolder({ ...project, path: moved }, files)).toEqual({ kind: 'present' })
  expect(inspectProjectFolder(newProject(moved), files)).toEqual({
    kind: 'bookmark',
    bookmark: [42],
  })
})

test('a parent move remaps missing checkouts and preserves worktree metadata', async () => {
  const f = fixture()
  await relocateProject(f.client, project, moved, files, () => true)
  expect(f.catalog.projects[0]).toMatchObject({ id: project.id, path: moved, bookmark: [42] })
  expect(f.catalog.sessions[0]?.workspace).toEqual({
    kind: 'worktree',
    name: 'topic',
    baseBranch: 'main',
    path: '/new/worktrees/repo/topic/repo',
  })
  expect(f.repairs()).toEqual(['/new/worktrees/repo/topic/repo'])
})

test('a surviving checkout is repaired in place without rewriting the task', async () => {
  const f = fixture()
  await relocateProject(f.client, project, moved, { ...files, directory: () => true }, () => true)
  expect(f.calls).not.toContain('hydrateSession')
  expect(f.repairs()).toEqual([checkout])
  expect(f.catalog.sessions[0]).toBe(f.task)
})

test('duplicate folders, cancelled scans, running tasks and reserved workspaces cannot relocate', async () => {
  const f = fixture()
  const relocate = () => relocateProject(f.client, project, moved, files, () => true)
  f.catalog.projects.push(newProject(moved))
  await expect(relocate()).rejects.toBeInstanceOf(ProjectPathInUse)
  f.catalog.projects.pop()
  await withWorkspaceUse(f.task.id, async () => {
    await expect(relocate()).rejects.toThrow('using')
  })
  f.task.status = 'working'
  await expect(relocate()).rejects.toThrow('busy')
  await expect(relocateProject(f.client, project, moved, files, () => false)).rejects.toThrow(
    'changed',
  )
  expect(f.calls).not.toContain('saveTaskState')
})

test('scan backfills missing bookmarks without probing projectless folders or rewriting existing bookmarks', async () => {
  const f = fixture()
  const existing = newProject('/new/existing')
  const scratch = newProject('/scratch/private')
  f.catalog.projects.push(existing, scratch)
  const observed: string[] = []
  await scanProjectFolders(
    f.client,
    { ...files, resolve: () => undefined },
    () => true,
    (row, missing) => observed.push(row.path + ':' + missing),
    () => {
      throw new Error('unexpected relocation')
    },
    (e) => {
      throw e
    },
  )
  expect(observed).toEqual(['/home/repo:true', '/new/existing:false'])
  expect(f.catalog.projects.map((row) => row.bookmark)).toEqual([[9], [42], undefined])
  expect(f.calls.filter((call) => call === 'saveTaskState')).toHaveLength(1)
})

test('a newer worktree assignment during hydration prevents the entire relocation', async () => {
  const f = fixture()
  const client = {
    connected: true,
    async request(command: Parameters<WakuClient['request']>[0]) {
      const reply = await f.client.request(command)
      if (command.type === 'hydrateSession') {
        f.catalog.sessions = [{ ...f.task, workspace: { kind: 'local' } }]
      }
      return reply
    },
  } as unknown as WakuClient
  await expect(relocateProject(client, project, moved, files, () => true)).rejects.toThrow(
    'changed',
  )
  expect(f.calls).not.toContain('saveTaskState')
  expect(f.calls).not.toContain('repairWorktrees')
})

test('automatic recovery stops if the old folder comes back before the write', async () => {
  const f = fixture()
  const observed: boolean[] = []
  await scanProjectFolders(
    f.client,
    {
      ...files,
      directory: (path) =>
        path === project.path ? f.calls.includes('hydrateSession') : files.directory(path),
    },
    () => true,
    (_row, missing) => observed.push(missing),
    () => {
      throw new Error('unexpected relocation')
    },
    () => {},
  )
  expect(observed).toEqual([false])
  expect(f.calls).toContain('hydrateSession')
  expect(f.calls).not.toContain('saveTaskState')
  expect(f.calls).not.toContain('repairWorktrees')
})

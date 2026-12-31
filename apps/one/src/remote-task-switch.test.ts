import { expect, test } from 'bun:test'
import type { AgentSession, ResponsePayload, WakuClient } from '@waku/client'
import { createDesktopWorkspaceCatalogs } from './desktop-workspace-catalogs'
import { createRemoteDaemons } from './remote-daemons'
import { remoteSwitchRows, currentSwitchTarget } from './remote-task-switch'
import {
  createDesktopNavigationHistory,
  readDesktopTaskHistory,
  writeDesktopTaskHistory,
} from './desktop-navigation-history'
import { taskCursor, recentTasks, saveRecentTasks } from './task-switch'

test('switching across identical local and remote task IDs keeps original host and project ownership', async () => {
  const remotes = createRemoteDaemons(async ({ id }) => ({
    client: {} as WakuClient,
    close() {},
    subscribe: () => () => {},
    load: async () =>
      ({
        type: 'taskState',
        projects: [{ id: 'repo', name: 'Repo ' + id, path: '/repo' }],
        sessions: [{ id: 'same', project_id: 'repo', detail_loaded: false, created_at: 1 }],
      }) as unknown as Extract<ResponsePayload, { type: 'taskState' }>,
  }))
  const catalogs = createDesktopWorkspaceCatalogs(remotes, () => null)
  const hosts = ['a', 'b'].map((id) => ({
    id,
    name: id,
    transport: { kind: 'ssh' as const, destination: id },
  }))
  try {
    remotes.setHosts(hosts)
    await remotes.connect('a')
    await remotes.connect('b')
    const rows = catalogs.remoteSidebarTasks()
    const scopes = new Map<object, string>()
    for (const { target } of rows)
      scopes.set(target.identity, (await remotes.terminalScopeFor(target.hostId, target.identity))!)
    const list = remoteSwitchRows(rows, catalogs, scopes)
    const a = list.selectionKeys.get(JSON.stringify(['a', 'same']))!
    const b = list.selectionKeys.get(JSON.stringify(['b', 'same']))!
    const local = { id: 'same', detail_loaded: false, created_at: 2 } as AgentSession
    expect(taskCursor([local, ...list.tasks], () => false, [b, local.id], a, false)?.ids).toEqual([
      a,
      b,
      'same',
    ])
    expect(list.names.get(list.tasks.find((row) => row.id === b)!.project_id)).toBe('Repo b')
    const target = list.targets.get(a)!
    const history = createDesktopNavigationHistory()
    const visit = (key: string) => {
      const row = list.targets.get(key)!
      return {
        kind: 'remote' as const,
        id: row.sessionId,
        hostId: row.hostId,
        identity: row.identity,
      }
    }
    const here = { kind: 'task' as const, id: 'same' }
    history.bindRemoteTasks(list.history)
    history.visit(visit(a))
    history.visit(here)
    history.visit(visit(b))
    expect(history.begin(-1, () => true)).toEqual(here)
    history.visit(here)
    let raw = ''
    const storage = {
      getItem: () => raw,
      setItem: (_: string, value: string) => {
        raw = value
      },
    }
    writeDesktopTaskHistory(
      storage,
      'window',
      history.snapshot(() => true),
    )
    expect(raw).not.toContain('identity')
    const restored = createDesktopNavigationHistory()
    restored.restore(readDesktopTaskHistory(storage, 'window'), here)
    restored.bindRemoteTasks(remoteSwitchRows([], undefined, scopes).history)
    expect(restored.canMove(-1, () => true)).toBe(false)
    expect(restored.snapshot(() => true)).toEqual(history.snapshot(() => true))
    restored.bindRemoteTasks(list.history)
    expect(restored.begin(1, () => true)).toEqual(visit(b))
    restored.visit(visit(b))
    expect(restored.begin(-1, () => true)).toEqual(here)
    restored.visit(here)
    expect(restored.begin(-1, () => true)).toEqual(visit(a))
    restored.visit(visit(a))

    expect(currentSwitchTarget(target, list.targets.get(a), catalogs)?.sessionId).toBe('same')
    expect(currentSwitchTarget(target, list.targets.get(b), catalogs)).toBeNull()
    expect(currentSwitchTarget(target, { ...target, projectId: 'other' }, catalogs)).toBeNull()
    remotes.setHosts([{ ...hosts[0], transport: { kind: 'ssh', destination: 'new' } }, hosts[1]])
    expect(currentSwitchTarget(target, target, catalogs)).toBeNull()
    expect(remoteSwitchRows(rows, catalogs, scopes).tasks.map((task) => task.id)).toEqual([b])
    await remotes.connect('a')
    const replacement = remotes.identityFor('a')!
    scopes.set(replacement, (await remotes.terminalScopeFor('a', replacement))!)
    const changed = remoteSwitchRows(catalogs.remoteSidebarTasks(), catalogs, scopes)
    expect(changed.targets.has(a)).toBe(false)
    expect(changed.targets.size).toBe(2)
    const repointed = createDesktopNavigationHistory()
    repointed.restore(readDesktopTaskHistory(storage, 'window'), here)
    repointed.bindRemoteTasks(changed.history)
    expect(repointed.begin(-1, () => true)).toBeNull()
    expect(repointed.begin(1, () => true)).toEqual(visit(b))

    const privateHistory = createDesktopNavigationHistory()
    const hidden = remoteSwitchRows(
      rows.map((row) => ({
        ...row,
        task: { ...row.task, incognito: true },
      })),
      catalogs,
      scopes,
    )
    privateHistory.restore(readDesktopTaskHistory(storage, 'window'), here)
    privateHistory.bindRemoteTasks(hidden.history)
    expect(privateHistory.canMove(1, () => true)).toBe(false)
    privateHistory.visit(visit(b))
    privateHistory.visit(here)
    expect(privateHistory.snapshot(() => true).forward).toEqual([])
    expect(privateHistory.snapshot(() => true).back).toEqual([
      { kind: 'remoteTask', key: a },
      'same',
    ])
  } finally {
    catalogs.dispose()
    await remotes.stop()
  }
})

test('a late catalog retains only previously saved public remote visits', () => {
  let value: string | null = null
  const storage = {
    getItem: () => value,
    setItem: (_: string, data: string) => {
      value = data
    },
  }
  const row = (id: string, incognito = false) =>
    ({
      id: JSON.stringify(['remote-terminal-v1:' + 'a'.repeat(64), id]),
      incognito,
      detail_loaded: false,
    }) as AgentSession
  const ordinary = row('one')
  const secret = row('private', true)
  const recent = [secret.id, ordinary.id]
  saveRecentTasks(storage, 'local', recent, [secret, ordinary])
  saveRecentTasks(storage, 'local', recent, [])
  expect(recentTasks(storage, 'local')).toEqual([ordinary.id])
  saveRecentTasks(storage, 'local', recent, [row('one', true)])
  expect(recentTasks(storage, 'local')).toEqual([])
})

test('a new visit repairs malformed history without carrying unknown remote references', () => {
  let value = '{'
  const storage = {
    getItem: () => value,
    setItem: (_: string, data: string) => {
      value = data
    },
  }
  const task = { id: 'local', detail_loaded: false } as AgentSession
  saveRecentTasks(storage, 'local', ['local', '["remote-terminal-v1:bad","id"]'], [task])
  expect(recentTasks(storage, 'local')).toEqual(['local'])
})

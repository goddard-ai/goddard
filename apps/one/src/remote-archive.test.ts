import { expect, test } from 'bun:test'
import type { AgentSession, ResponsePayload, WakuClient } from '@waku/client'
import { createDesktopWorkspaceCatalogs } from './desktop-workspace-catalogs'
import { createRemoteDaemons } from './remote-daemons'
import { remoteDock } from './remote-terminals'

async function fixture(worktree = true) {
  const calls: string[] = []
  const errors: string[] = []
  let task = {
    id: 'task',
    project_id: 'p',
    metadata_revision: 4,
    status: 'idle',
    detail_loaded: false,
    archived_at: null,
    workspace: worktree ? { kind: 'worktree', path: '/branch', name: 'branch' } : { kind: 'local' },
  } as AgentSession
  const load = async () =>
    ({
      type: 'taskState',
      projects: [{ id: 'p', path: '/repo' }],
      sessions: [task],
    }) as unknown as Extract<ResponsePayload, { type: 'taskState' }>
  const client = {
    connected: true,
    async request(command: any) {
      const op = command.operation?.type ?? command.type
      calls.push(op)
      const reply = (result: unknown) => ({ type: 'workspace', result })
      switch (op) {
        case 'loadTaskState':
          return load()
        case 'applySidebarIntent':
          expect(command.intent.expected_revision).toBe(task.metadata_revision)
          task = {
            ...task,
            archived_at: command.intent.edit.edit.archived_at,
            metadata_revision: task.metadata_revision! + 1,
          }
          return { type: 'sidebarIntent', result: { type: 'task', session: task } }
        case 'inspectArchivePreview':
          return reply({
            type: 'archivePreview',
            preview: { files: [{ path: 'dirty' }], unpushed_commits: [] },
          })
        case 'hydrateSession':
          return { type: 'session', session: { ...task, detail_loaded: true, turns: [] } }
        case 'attachSession':
          return { type: 'sessionRuntime', runtimeId: null }
        case 'listWorktrees':
          return reply({ type: 'repoWorktrees', entries: [{ path: '/branch', isMain: false }] })
        case 'hasRef':
          return reply({ type: 'bool', value: true })
        case 'ensureWorktree':
          expect(command.operation.path).toBe('/branch')
          expect(command.operation.base_ref).toBe('refs/waku/session-task-archive')
          return reply({ type: 'worktreeEnsured', created: false })
        case 'captureRef':
        case 'removeWorktree':
          return reply({ type: 'ack' })
        default:
          throw Error(op)
      }
    },
  } as unknown as WakuClient
  const remotes = createRemoteDaemons(async () => ({
    client,
    load,
    close() {},
    subscribe: () => () => {},
  }))
  const catalogs = createDesktopWorkspaceCatalogs(remotes, () => null)
  const point = (destination: string) =>
    remotes.setHosts([{ id: 'host', name: 'Remote', transport: { kind: 'ssh', destination } }])
  point('first')
  await remotes.connect('host')
  const { target } = catalogs.remoteSidebarTasks()[0]!
  const run = catalogs.archives.forTask(target)
  return {
    calls,
    errors,
    point,
    target,
    catalogs,
    archive: (confirm = async () => true) =>
      run(
        task,
        false,
        confirm,
        () => true,
        (msg) => errors.push(msg),
      ),
    undo: (receipt: AgentSession) =>
      run(
        receipt,
        true,
        async () => true,
        () => true,
        (msg) => errors.push(msg),
      ),
    async stop() {
      catalogs.dispose()
      await remotes.stop()
    },
  }
}

test('remote archive and undo use the saved revision and refresh the owning sidebar', async () => {
  const f = await fixture(false)
  try {
    const receipt = await f.archive()
    expect(f.catalogs.remoteSidebarTasks()).toHaveLength(0)
    await f.undo(receipt!)
    expect(f.catalogs.remoteSidebarTasks()).toHaveLength(1)
    expect(f.calls).toEqual([
      'loadTaskState',
      'applySidebarIntent',
      'loadTaskState',
      'applySidebarIntent',
    ])
  } finally {
    await f.stop()
  }
})
test('cancel and repoint during a remote worktree warning cannot write', async () => {
  const f = await fixture()
  try {
    expect(await f.archive(async () => false)).toBeNull()
    await expect(
      f.archive(async () => {
        f.point('replacement')
        return true
      }),
    ).rejects.toThrow()
    expect(f.calls).not.toContain('applySidebarIntent')
  } finally {
    await f.stop()
  }
})
test('another dock on this host holds cleanup until closure then snapshots before removal once', async () => {
  const f = await fixture()
  try {
    const dock = remoteDock(f.target.identity, 'other', '/branch/subdir')
    dock.open()
    remoteDock({}, 'task', '/branch').open()
    await f.archive()
    await f.catalogs.archives.drain()
    expect(f.calls).not.toContain('captureRef')
    dock.close(dock.state.selected)
    await f.catalogs.archives.drain()
    await f.catalogs.archives.drain()
    expect(f.errors).toEqual([])
    expect(f.calls.filter((op) => ['captureRef', 'hasRef', 'removeWorktree'].includes(op))).toEqual(
      ['captureRef', 'hasRef', 'removeWorktree'],
    )
  } finally {
    await f.stop()
  }
})
test('a replacement host never inherits pending cleanup or undo', async () => {
  const f = await fixture()
  try {
    const receipt = await f.archive()
    f.point('replacement')
    await f.catalogs.reconnectHost('host')
    await f.catalogs.archives.drain()
    await expect(f.undo(receipt!)).rejects.toThrow('unavailable')
    expect(f.calls).not.toContain('removeWorktree')
    expect(f.calls.filter((op) => op === 'applySidebarIntent')).toHaveLength(1)
  } finally {
    await f.stop()
  }
})

test('undo before cleanup cancels pending remote worktree removal', async () => {
  const f = await fixture()
  try {
    const receipt = await f.archive()
    await f.undo(receipt!)
    await f.catalogs.archives.drain()
    expect(f.calls).toContain('ensureWorktree')
    expect(f.calls).not.toContain('captureRef')
    expect(f.calls).not.toContain('removeWorktree')
    expect(f.catalogs.remoteSidebarTasks()).toHaveLength(1)
  } finally {
    await f.stop()
  }
})

import { afterEach, beforeEach, expect, test } from 'bun:test'
import type { AgentSession, ResponsePayload, WakuClient } from '@waku/client'
import { createDesktopWorkspaceCatalogs } from './desktop-workspace-catalogs'
import { createRemoteDaemons } from './remote-daemons'
import { remainingArchiveReceipts } from './archive-batch'
import { remoteDock } from './remote-terminals'

const priorStorage = Object.getOwnPropertyDescriptor(globalThis, 'localStorage')
beforeEach(() => {
  const values = new Map<string, string>()
  Object.defineProperty(globalThis, 'localStorage', {
    configurable: true,
    value: {
      get length() {
        return values.size
      },
      key: (index: number) => [...values.keys()][index] ?? null,
      getItem: (key: string) => values.get(key) ?? null,
      setItem: (key: string, value: string) => values.set(key, value),
      removeItem: (key: string) => values.delete(key),
    },
  })
})
afterEach(() => {
  if (priorStorage) Object.defineProperty(globalThis, 'localStorage', priorStorage)
  else Reflect.deleteProperty(globalThis, 'localStorage')
})

async function fixture(worktree = true, planning = false) {
  const calls: string[] = []
  const errors: string[] = []
  const failures = { remove: false, capture: false }
  let task = {
    ...(planning ? { boss_managed: true, planning: { idea: 'Draft' } } : {}),
    id: 'task',
    project_id: 'p',
    metadata_revision: 4,
    status: 'idle',
    updated_at: 0,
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
        case 'view':
          return { type: 'boss', result: { type: 'state', state: { planning: [] } } }
        case 'loadTaskState':
          return load()
        case 'applySidebarIntent':
          expect(command.intent.expected_revision).toBe(task.metadata_revision)
          if (command.intent.edit.edit.type === 'placement') {
            task = {
              ...task,
              ...command.intent.edit.edit,
              updated_at: command.intent.edit.edit.dormant_at ?? task.updated_at,
              metadata_revision: task.metadata_revision! + 1,
            }
            return { type: 'sidebarIntent', result: { type: 'task', session: task } }
          }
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
        case 'setDesktopQueuedPrompt':
          expect(command.message.content).toContain('goddard-agent archive task')
          return { type: 'ack' }
        case 'hydrateSession':
          return {
            type: 'session',
            session: { ...task, messages: [], detail_loaded: true, turns: [] },
          }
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
        case 'captureCommittedRef':
          if (failures.capture) throw new Error('Could not preserve HEAD')
          return reply({ type: 'ack' })
        case 'captureRef':
          return reply({ type: 'ack' })
        case 'removeWorktree':
          if (failures.remove) throw new Error('lost acknowledgement')
          return reply({ type: 'ack' })
        default:
          throw Error(op)
      }
    },
  } as unknown as WakuClient
  const refresh = { fail: false, stale: false }
  const original = await load()
  const newRemotes = () =>
    createRemoteDaemons(async () => ({
      client,
      async load() {
        if (refresh.fail) throw new Error('Temporary catalog error')
        return refresh.stale ? original : load()
      },
      close() {},
      subscribe: () => () => {},
    }))
  let remotes = newRemotes()
  let catalogs = createDesktopWorkspaceCatalogs(remotes, () => null)
  const point = (destination: string) =>
    remotes.setHosts([{ id: 'host', name: 'Remote', transport: { kind: 'ssh', destination } }])
  point('first')
  await remotes.connect('host')
  const { target } = catalogs.remoteSidebarTasks()[0]!
  const run = catalogs.archives.forTask(target)
  return {
    refresh,
    failures,
    get remotes() {
      return remotes
    },
    restoreElsewhere() {
      task = {
        ...task,
        metadata_revision: task.metadata_revision! + 1,
        archived_at: null,
        dormant_at: null,
      }
    },
    calls,
    errors,
    point,
    target,
    get catalogs() {
      return catalogs
    },
    async restart(destination = 'first') {
      catalogs.dispose()
      await remotes.stop()
      remotes = newRemotes()
      catalogs = createDesktopWorkspaceCatalogs(remotes, () => null)
      point(destination)
      await remotes.connect('host')
    },
    archive: (
      confirm: import('./task-archive').ArchiveContext['confirm'] = async () => true,
      inspecting?: (active: boolean) => void,
    ) =>
      run(
        task,
        false,
        confirm,
        () => true,
        (msg) => errors.push(msg),
        inspecting,
        planning ? { type: 'plan' } : undefined,
      ),
    sweep: (confirm = async () => true) =>
      catalogs.archives.forTask(target, { days: null })(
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

test('remote sweep snapshots and removes only its original host worktree', async () => {
  const f = await fixture()
  try {
    const receipt = await f.sweep()
    expect(receipt?.dormant_at).toBeGreaterThan(0)
    expect(receipt?.archived_at).toBeNull()
    const dock = remoteDock(f.target.identity, 'other', '/branch/subdir')
    dock.open()
    await f.catalogs.archives.drain()
    expect(f.calls).not.toContain('removeWorktree')
    dock.close(dock.state.selected)
    await f.catalogs.archives.drain()
    expect(f.calls.filter((op) => op === 'removeWorktree')).toHaveLength(1)
  } finally {
    await f.stop()
  }
})

test('remote sweep cancellation, host replacement, and restore prevent cleanup', async () => {
  const f = await fixture()
  try {
    expect(await f.sweep(async () => false)).toBeNull()
    await expect(
      f.sweep(async () => {
        f.point('replacement')
        return true
      }),
    ).rejects.toThrow()
    expect(f.calls).not.toContain('applySidebarIntent')
  } finally {
    await f.stop()
  }
  const g = await fixture()
  try {
    await g.sweep()
    g.restoreElsewhere()
    await g.catalogs.reconnectHost('host')
    await g.catalogs.archives.drain()
    expect(g.calls).not.toContain('removeWorktree')
  } finally {
    await g.stop()
  }
})

for (const kind of ['archive', 'sweep'] as const) {
  test(`remote ${kind} cleanup recovers its confirmed receipt after restart`, async () => {
    const f = await fixture()
    try {
      await f[kind]()
      await f.restart()
      await f.catalogs.archives.drain()
      expect(f.calls.filter((op) => op === 'applySidebarIntent')).toHaveLength(1)
      expect(f.calls.filter((op) => op === 'removeWorktree')).toHaveLength(1)
      await f.restart()
      await f.catalogs.archives.drain()
      expect(f.calls.filter((op) => op === 'removeWorktree')).toHaveLength(1)
    } finally {
      await f.stop()
    }
  })
}

test('remote cleanup recovery does not cross a repointed host', async () => {
  const f = await fixture()
  try {
    await f.sweep()
    await f.restart('replacement')
    await f.catalogs.archives.drain()
    expect(f.calls).not.toContain('removeWorktree')
    await f.restart('first')
    await f.catalogs.archives.drain()
    expect(f.calls.filter((op) => op === 'removeWorktree')).toHaveLength(1)
  } finally {
    await f.stop()
  }
})

test('remote recovery waits for a catalog newer than its receipt', async () => {
  const f = await fixture()
  try {
    await f.sweep()
    f.refresh.stale = true
    await f.restart()
    await f.catalogs.archives.drain()
    expect(f.calls).not.toContain('removeWorktree')
    f.refresh.stale = false
    await f.catalogs.reconnectHost('host')
    await f.catalogs.archives.drain()
    expect(f.calls.filter((op) => op === 'removeWorktree')).toHaveLength(1)
  } finally {
    await f.stop()
  }
})

test('remote cleanup with a lost removal acknowledgment is not replayed after restart', async () => {
  const f = await fixture()
  try {
    await f.sweep()
    f.failures.remove = true
    await f.catalogs.archives.drain()
    expect(f.calls.filter((op) => op === 'removeWorktree')).toHaveLength(1)
    f.failures.remove = false
    await f.restart()
    await f.catalogs.archives.drain()
    expect(f.calls.filter((op) => op === 'removeWorktree')).toHaveLength(1)
  } finally {
    await f.stop()
  }
})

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
    const progress: boolean[] = []
    expect(await f.archive(async () => {
      expect(progress).toEqual([true, false])
      return false
    }, active => progress.push(active))).toBeNull()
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

for (const mode of ['fail', 'stale'] as const) {
  const reason = mode === 'fail' ? 'failed' : 'stale'
  test(
    'remote archive survives a ' + reason + ' catalog refresh until the receipt is visible',
    async () => {
      const f = await fixture()
      try {
        f.refresh[mode] = true
        await f.archive()
        await f.catalogs.archives.drain()
        expect(f.calls).not.toContain('removeWorktree')
        f.refresh[mode] = false
        if (mode === 'fail') await f.catalogs.reconnectHost('host')
        await f.catalogs.archives.drain()
        expect(f.calls.filter((op) => op === 'applySidebarIntent')).toHaveLength(1)
        expect(f.calls.filter((op) => op === 'removeWorktree')).toHaveLength(1)
      } finally {
        await f.stop()
      }
    },
  )
}

test('a newer external restore supersedes an archive awaiting catalog refresh', async () => {
  const f = await fixture()
  try {
    f.refresh.stale = true
    await f.archive()
    f.restoreElsewhere()
    f.refresh.stale = false
    await f.catalogs.archives.drain()
    expect(f.catalogs.remoteSidebarTasks()[0]?.task.metadata_revision).toBe(6)
    expect(f.calls).not.toContain('captureRef')
    expect(f.calls).not.toContain('removeWorktree')
  } finally {
    await f.stop()
  }
})

test('a saved remote terminal holds its worktree after an app restart', async () => {
  const f = await fixture()
  try {
    const transport = await f.remotes.terminalScopeFor('host', f.target.identity)
    expect(transport).not.toBeNull()
    const scope = JSON.stringify([transport, 'other', '/branch/subdir'])
    const saved = remoteDock({}, 'other', '/branch/subdir')
    saved.open()
    saved.state.panes[0]!.started = true
    saved.saveLayout(localStorage, scope)
    await f.archive()
    await f.catalogs.archives.drain()
    expect(f.calls).not.toContain('removeWorktree')
    saved.close(saved.state.selected)
    saved.saveLayout(localStorage, scope)
    await f.catalogs.archives.drain()
    expect(f.calls.filter((op) => op === 'removeWorktree')).toHaveLength(1)
  } finally {
    await f.stop()
  }
})

test('remote cleanup checks saved pane ownership even when restoration would skip the pane', async () => {
  const f = await fixture()
  try {
    const transport = await f.remotes.terminalScopeFor('host', f.target.identity)
    const scope = JSON.stringify([transport, 'other', '/repo'])
    const key = 'goddard.one.terminal-layout.v1:' + encodeURIComponent(scope)
    const pane = { id: crypto.randomUUID(), owner: 'other', cwd: '/repo', directory: '/repo' }
    const save = (terminals: object[]) => localStorage.setItem(key, JSON.stringify({ terminals }))
    await f.archive()
    for (const damaged of [
      { ...pane, id: '', directory: '/branch/sub' },
      { ...pane, directory: '/branch/sub' }, // Duplicate ID after a different first record.
      { ...pane, id: crypto.randomUUID(), directory: '/repo/../branch' },
      { ...pane, id: crypto.randomUUID(), owner: 'task' },
      { ...pane, id: crypto.randomUUID(), cwd: '/wrong-root' },
    ]) {
      save([pane, damaged])
      await f.catalogs.archives.drain()
      expect(f.calls).not.toContain('removeWorktree')
    }
    save([pane])
    await f.catalogs.archives.drain()
    expect(f.calls.filter((op) => op === 'removeWorktree')).toHaveLength(1)
  } finally {
    await f.stop()
  }
})

test('saved terminals on another remote host do not hold this host worktree', async () => {
  const f = await fixture()
  try {
    const scope = JSON.stringify(['remote-terminal-v1:another-host', 'other', '/branch/subdir'])
    const saved = remoteDock({}, 'other', '/branch/subdir')
    saved.open()
    saved.state.panes[0]!.started = true
    saved.saveLayout(localStorage, scope)
    await f.archive()
    await f.catalogs.archives.drain()
    expect(f.calls.filter((op) => op === 'removeWorktree')).toHaveLength(1)
  } finally {
    await f.stop()
  }
})

test('a temporary saved-layout read failure leaves archive cleanup retryable', async () => {
  const f = await fixture()
  const descriptor = Object.getOwnPropertyDescriptor(localStorage, 'length')!
  try {
    await f.archive()
    Object.defineProperty(localStorage, 'length', {
      configurable: true,
      get() {
        throw Error('unavailable')
      },
    })
    await f.catalogs.archives.drain()
    expect(f.calls).not.toContain('removeWorktree')
    Object.defineProperty(localStorage, 'length', descriptor)
    await f.catalogs.archives.drain()
    expect(f.calls.filter((op) => op === 'removeWorktree')).toHaveLength(1)
  } finally {
    Object.defineProperty(localStorage, 'length', descriptor)
    await f.stop()
  }
})

test('a lost worktree removal acknowledgement is never retried', async () => {
  const f = await fixture()
  try {
    f.failures.remove = true
    await f.archive()
    await f.catalogs.archives.drain()
    expect(f.calls.filter((op) => op === 'removeWorktree')).toHaveLength(1)
    expect(f.errors).toHaveLength(1)
    f.failures.remove = false
    await f.catalogs.reconnectHost('host')
    await f.catalogs.archives.drain()
    expect(f.calls.filter((op) => op === 'removeWorktree')).toHaveLength(1)
  } finally {
    await f.stop()
  }
})

test('a remote clean archive snapshots only committed work on the original host', async () => {
  const f = await fixture()
  try {
    await f.archive(async (warning) => {
      expect(warning.canClean).toBeTrue()
      return 'clean'
    })
    await f.catalogs.archives.drain()
    expect(f.calls).toContain('captureCommittedRef')
    expect(f.calls).not.toContain('captureRef')
    expect(f.calls).toContain('removeWorktree')
  } finally {
    await f.stop()
  }
})

test('a failed remote clean does not retry a discard against later changes', async () => {
  const f = await fixture()
  try {
    f.failures.capture = true
    await f.archive(async () => 'clean')
    await f.catalogs.archives.drain()
    f.failures.capture = false
    await f.catalogs.archives.drain()
    expect(f.calls.filter((op) => op === 'captureCommittedRef')).toHaveLength(1)
    expect(f.calls).not.toContain('removeWorktree')
  } finally {
    await f.stop()
  }
})

test('remote agent cleanup queues on the owning host without retiring the task', async () => {
  const f = await fixture()
  try {
    expect(await f.archive(async () => 'agent')).toBeNull()
    expect(f.calls.filter((op) => op === 'setDesktopQueuedPrompt')).toHaveLength(1)
    expect(f.calls).not.toContain('applySidebarIntent')
    expect(f.calls).not.toContain('removeWorktree')
  } finally {
    await f.stop()
  }
})

test('remote archive cleanup waits for recovery on the matching project and transport', async () => {
  const f = await fixture()
  try {
    const transport = await f.remotes.terminalScopeFor('host', f.target.identity)
    const rewind = 'goddard.one.rewind.v1:' + encodeURIComponent(JSON.stringify(['remote', transport])) + ':task'
    const commit = 'goddard.one.pending-commit:' + JSON.stringify([JSON.stringify(['remote', 'host', 'p']), '/branch'])
    localStorage.setItem(commit, 'pending')
    await f.archive()
    await f.catalogs.archives.drain()
    expect(f.calls).not.toContain('captureRef')
    localStorage.removeItem(commit)
    localStorage.setItem(rewind, 'pending')
    await f.catalogs.archives.drain()
    expect(f.calls).not.toContain('removeWorktree')
    localStorage.removeItem(rewind)
    await f.catalogs.archives.drain()
    expect(f.calls.filter(op => op === 'removeWorktree')).toHaveLength(1)
  } finally {
    await f.stop()
  }
})

test('remote Undo follows its host catalog through external restoration and host replacement', async () => {
  const f = await fixture(false)
  try {
    const owner = f.catalogs.archives.forTask(f.target)
    const receipt = (await f.archive())!
    expect(owner.hostId).toBe('host')
    expect(remainingArchiveReceipts([receipt], owner.sessions())).toEqual([receipt])
    f.restoreElsewhere()
    await f.remotes.connect('host')
    expect(remainingArchiveReceipts([receipt], owner.sessions())).toEqual([])
    f.point('replacement')
    await f.remotes.connect('host')
    expect(owner.sessions()).toBeUndefined()
    expect(f.calls.filter(op => op === 'applySidebarIntent')).toHaveLength(1)
  } finally {
    await f.stop()
  }
})

test('remote plan archive and undo stay on the owning host without workspace cleanup', async () => {
  const f = await fixture(false, true)
  try {
    const receipt = await f.archive()
    expect(receipt?.archived_at).toBeGreaterThan(0)
    expect(f.calls).toContain('view')
    expect(f.catalogs.remoteSidebarTasks()).toHaveLength(0)
    await f.undo(receipt!)
    expect(f.catalogs.remoteSidebarTasks()).toHaveLength(1)
    expect(f.calls.filter(call => call === 'applySidebarIntent')).toHaveLength(2)
    expect(f.calls).not.toContain('removeWorktree')
  } finally {
    await f.stop()
  }
})

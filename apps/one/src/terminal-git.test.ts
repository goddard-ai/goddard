import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { beginGitOperation, registerGitPanel } from './git-operation'
import { gitTabMessage } from './panel-tabs'
import { remoteGitTarget } from './remote-git'
import {
  bindTerminalGit,
  createTerminalGitDraft,
  remoteTerminalGitDaemon,
  terminalGitTarget,
  terminalGitDirectory,
  watchTerminalGitRoot,
  type TerminalGitRoot,
} from './terminal-git'

test('standalone Git waits for its own daemon and rejects late roots across reconnects and pane changes', async () => {
  let changed = (_state: string) => {}
  const requests: unknown[] = []
  const replies: Array<(root: string | null) => void> = []
  const daemon = {
    connected: true,
    subscribeConnectionState(listener: typeof changed) {
      changed = listener
      listener('connected')
      return () => {
        changed = () => {}
      }
    },
    request(command: unknown) {
      requests.push(command)
      return new Promise((resolve) =>
        replies.push((repository) =>
          resolve({
            type: 'workspace',
            result: { type: 'branchMetadata', snapshot: repository && { repository } },
          }),
        ),
      )
    },
  }
  const client = daemon as unknown as WakuClient
  const results: (TerminalGitRoot | null)[] = []
  const { stop } = watchTerminalGitRoot(client, 'pane', '/work/sub', (value) => results.push(value))
  expect(results).toEqual([null])
  expect(requests).toEqual([
    {
      type: 'workspace',
      operation: { type: 'inspectBranchMetadata', cwd: '/work/sub', identity_only: true },
    },
  ])
  daemon.connected = false
  changed('disconnected')
  daemon.connected = true
  changed('connected')
  replies[1]!('/work')
  replies[0]!('/obsolete')
  await Bun.sleep(0)
  const target = results.at(-1)!
  expect(target.root).toBe('/work')
  expect(target.scope).toBe('pane')
  expect(target.client).toBe(client)
  expect(target.current()).toBe(true)
  changed('connected')
  expect(target.current()).toBe(false)
  replies[2]!(null)
  await Bun.sleep(0)
  const empty = results.at(-1)!
  expect(empty.root).toBeNull()
  expect(empty.current()).toBe(true)
  const verify = empty.verifyRoot()
  replies[3]!(null)
  expect(await verify).toBe(false)
  changed('connected')
  stop()
  replies[4]!('/other')
  await Bun.sleep(0)
  expect(results.at(-1)).toBeNull()
})

test('terminal subdirectories share the root checkout while older receipts stay recoverable', () => {
  const records = new Map<string, string>()
  const storage = { getItem: (key: string) => records.get(key) ?? null }
  const nested = JSON.stringify(['local', '/repo/src'])
  const root = JSON.stringify(['local', '/repo'])
  const pick = () => terminalGitDirectory(storage, 'local', '/repo/src', '/repo')
  expect(pick()).toBe('/repo')
  const finish = beginGitOperation(nested)!
  try {
    expect(pick()).toBeNull()
  } finally {
    finish()
  }
  for (const prefix of ['goddard.one.pending-commit:', 'goddard.one.pending-sync:']) {
    records.set(prefix + nested, 'pending')
    expect(pick()).toBe('/repo/src')
    expect(terminalGitDirectory(storage, 'ssh', '/repo/src', '/repo')).toBe('/repo')
    const release = beginGitOperation(root)!
    try {
      expect(pick()).toBeNull()
    } finally {
      release()
    }
    records.set(prefix + root, 'pending')
    expect(pick()).toBeNull()
    records.delete(prefix + nested)
    expect(pick()).toBe('/repo')
    records.clear()
  }
})

test('SSH terminals use the same repository and linked checkout keys as their task panels', () => {
  const projects = [
    { id: 'p', path: '/repo' },
    { id: 'q', path: '/other' },
  ]
  const workspace = { kind: 'worktree' as const, path: '/linked', name: 'feature' }
  const task = { project_id: 'p', workspace }
  const catalog = { projects, sessions: [task, task] }
  const panel = remoteGitTarget('host', task, projects)!
  const project = remoteTerminalGitDaemon('host', panel.cwd, catalog)!
  expect(project).toBe(panel.daemon)
  expect(remoteTerminalGitDaemon('host', '/repo', catalog)).toBe(project)
  expect(remoteTerminalGitDaemon('other', '/repo', catalog)).not.toBe(project)
  expect(remoteTerminalGitDaemon('host', '/repo/nested', catalog)).toBeUndefined()
  expect(
    remoteTerminalGitDaemon('host', '/linked', {
      projects,
      sessions: [{ ...task, workspace: { ...workspace, adoptedBy: 'next' } }],
    }),
  ).toBeUndefined()
  expect(
    remoteTerminalGitDaemon('host', '/linked', {
      projects,
      sessions: [task, { ...task, project_id: 'q' }],
    }),
  ).toBeNull()
  expect(remoteTerminalGitDaemon('host', '/linked', { projects: [], sessions: [task] })).toBeNull()
  const key = JSON.stringify([panel.daemon, panel.cwd])
  const resolve = () =>
    terminalGitTarget({ getItem: () => null }, 'standalone', '/linked/src', '/linked', project)
  expect(resolve()).toEqual({ daemon: panel.daemon, cwd: panel.cwd })
  const finish = beginGitOperation(key)!
  try {
    expect(resolve()).toBeNull()
  } finally {
    finish()
  }
})

test('standalone SSH receipts keep their original scope without bypassing project recovery', () => {
  const records = new Map<string, string>()
  const storage = { getItem: (key: string) => records.get(key) ?? null }
  const project = JSON.stringify(['remote', 'host', 'p'])
  const shared = JSON.stringify([project, '/repo'])
  const resolve = () => terminalGitTarget(storage, 'standalone', '/repo/src', '/repo', project)
  for (const path of ['/repo', '/repo/src']) {
    const original = 'goddard.one.pending-sync:' + JSON.stringify(['standalone', path])
    records.set(original, 'old')
    expect(resolve()).toEqual({ daemon: 'standalone', cwd: path })
    const unregister = registerGitPanel(shared, { available: () => false, changing() {} })
    try {
      expect(resolve()).toBeNull()
    } finally {
      unregister()
    }
    records.set('goddard.one.pending-commit:' + shared, 'pending')
    expect(resolve()).toBeNull()
    expect(records.get(original)).toBe('old')
    records.delete(original)
    expect(resolve()).toEqual({ daemon: project, cwd: '/repo' })
    records.clear()
  }
})

test('terminal recovery returns to the shared checkout only after the last old receipt clears', async () => {
  for (const project of [undefined, 'remote-project']) {
    const storage = new Map<string, string>()
    const visit = { root: '/repo', verifyRoot: async () => true }
    const bind = () =>
      bindTerminalGit(
        { getItem: (key) => storage.get(key) ?? null },
        'shell',
        '/repo/src',
        visit,
        project,
      )!
    const legacy = JSON.stringify(['shell', '/repo/src'])
    const commit = 'goddard.one.pending-commit:' + legacy
    const sync = 'goddard.one.pending-sync:' + legacy
    storage.set(commit, 'lost')
    storage.set(sync, 'pending')
    const recovery = bind()
    expect(recovery.cwd).toBe('/repo/src')
    expect(recovery.daemon).toBe('shell')
    const finish = beginGitOperation(legacy)!
    try {
      expect(await recovery.verifyRoot()).toBe(true)
      storage.delete(commit)
      expect(recovery.recovered?.()).toBe(false)
      expect(await recovery.verifyRoot()).toBe(true)
      storage.delete(sync)
      expect(recovery.recovered?.()).toBe(true)
      expect(await recovery.verifyRoot()).toBe(false)
    } finally {
      finish()
    }
    const shared = bind()
    expect(shared.cwd).toBe('/repo')
    expect(shared.daemon).toBe(project ?? 'shell')
    expect(shared.recovered).toBeUndefined()
    const release = beginGitOperation(JSON.stringify([shared.daemon, shared.cwd]))!
    try {
      expect(await shared.verifyRoot()).toBe(true)
    } finally {
      release()
    }
  }
})

test('a changed SSH journal owner during the root probe invalidates the open command', async () => {
  const entries = new Map<string, string>()
  const old = 'goddard.one.pending-commit:' + JSON.stringify(['shell', '/repo'])
  const shared = 'goddard.one.pending-sync:' + JSON.stringify(['project', '/repo'])
  const storage = { getItem: (key: string) => entries.get(key) ?? null }
  let change = () => {}
  const visit = {
    root: '/repo',
    verifyRoot: async () => {
      change()
      return true
    },
  }
  const bind = () => bindTerminalGit(storage, 'shell', '/repo/src', visit, 'project')!
  const panel = bind()
  change = () => {
    entries.set(old, 'lost')
  }
  expect(await panel.verifyRoot()).toBe(false)
  const recovery = bind()
  expect(recovery.daemon).toBe('shell')
  change = () => {
    entries.set(shared, 'sync')
  }
  expect(await recovery.verifyRoot()).toBe(false)
  expect(entries.get(old)).toBe('lost')
  change = () => {
    entries.clear()
  }
  expect(await recovery.verifyRoot()).toBe(false)
  expect(recovery.recovered?.()).toBe(true)
  expect(bind().daemon).toBe('project')
})

test('a nested repository replacing the terminal checkout invalidates the open review', async () => {
  const roots = ['/repo', '/repo', '/repo/sub']
  const client = {
    connected: true,
    subscribeConnectionState(listener: (state: string) => void) {
      listener('connected')
      return () => {}
    },
    async request() {
      return {
        type: 'workspace',
        result: { type: 'branchMetadata', snapshot: { repository: roots.shift() } },
      }
    },
  } as unknown as WakuClient
  const visits: TerminalGitRoot[] = []
  const { stop } = watchTerminalGitRoot(client, 'pane', '/repo/sub', (value) => {
    if (value) visits.push(value)
  })
  await Bun.sleep(0)
  const original = visits[0]!
  expect(await original.verifyRoot()).toBe(true)
  expect(await original.verifyRoot()).toBe(false)
  expect(original.current()).toBe(false)
  expect(visits[1]?.root).toBe('/repo/sub')
  expect(visits[1]?.current()).toBe(true)
  expect(await original.verifyRoot()).toBe(false)
  stop()
  expect(visits[1]?.current()).toBe(false)
})

test('shell completion discovers repositories in place and keeps an unchanged review alive', async () => {
  let root: string | null = null
  let unavailable = true
  const client = {
    connected: true,
    subscribeConnectionState(listener: (state: string) => void) {
      listener('connected')
      return () => {}
    },
    async request() {
      if (unavailable) throw new Error('offline')
      return {
        type: 'workspace',
        result: { type: 'branchMetadata', snapshot: root && { repository: root } },
      }
    },
  } as unknown as WakuClient
  const visits: TerminalGitRoot[] = []
  const watcher = watchTerminalGitRoot(client, 'pane', '/work/sub', (value) => {
    if (value) visits.push(value)
  })
  await Bun.sleep(0)
  expect(visits).toHaveLength(0)
  unavailable = false
  expect(await watcher.refresh()).toBe(false)
  const empty = visits[0]!
  expect(await empty.refreshRoot()).toBe(true)
  expect(await empty.verifyRoot()).toBe(false)
  root = '/work'
  expect(await watcher.refresh()).toBe(false)
  expect(empty.current()).toBe(false)
  const outer = visits[1]!
  expect(outer.root).toBe('/work')
  expect(await watcher.refresh()).toBe(true)
  expect(await outer.verifyRoot()).toBe(true)
  expect(visits).toHaveLength(2)
  root = '/work/sub'
  expect(await outer.refreshRoot()).toBe(false)
  expect(await outer.verifyRoot()).toBe(false)
  expect(visits[2]?.root).toBe('/work/sub')
  root = null
  expect(await watcher.refresh()).toBe(false)
  expect(visits[3]?.root).toBeNull()
  expect(visits[2]?.current()).toBe(false)
  watcher.stop()
  expect(await watcher.refresh()).toBe(false)
})

test('a late shell scan cannot replace a newer checkout or authorize a stale mutation', async () => {
  const replies: ((root: string) => void)[] = []
  const client = {
    connected: true,
    subscribeConnectionState(listener: (state: string) => void) {
      listener('connected')
      return () => {}
    },
    request() {
      return new Promise((resolve) => {
        replies.push((repository) =>
          resolve({
            type: 'workspace',
            result: { type: 'branchMetadata', snapshot: { repository } },
          }),
        )
      })
    },
  } as unknown as WakuClient
  const visits: TerminalGitRoot[] = []
  const watcher = watchTerminalGitRoot(client, 'pane', '/work/sub', (value) => {
    if (value) visits.push(value)
  })
  replies[0]!('/work')
  await Bun.sleep(0)
  const scan = watcher.refresh()
  const mutation = visits[0]!.verifyRoot()
  const latest = watcher.refresh()
  replies[3]!('/work/sub')
  expect(await latest).toBe(false)
  replies[2]!('/work')
  replies[1]!('/obsolete')
  expect(await mutation).toBe(false)
  expect(await scan).toBe(false)
  expect(visits.map((visit) => visit.root)).toEqual(['/work', '/work/sub'])
  watcher.stop()
})

test('terminal drafts follow the resolved checkout across cd but never cross journal owners', () => {
  const panel = createTerminalGitDraft()
  const storage = { getItem: () => null }
  const first = terminalGitTarget(storage, 'host', '/repo/a', '/repo', 'project')!
  const second = terminalGitTarget(storage, 'host', '/repo/b', '/repo', 'project')!
  const draft = panel.resolve(first, '/repo')
  const edit = { owner: 'pane', branch: 'topic', message: 'subject\n\nbody' }
  draft.current = edit
  const reopened = panel.resolve(second, '/repo')
  expect(reopened).toBe(draft)
  expect(gitTabMessage(reopened.current!, 'pane', undefined)).toBeNull()
  expect(gitTabMessage(reopened.current!, 'pane', 'other')).toBeNull()
  expect(gitTabMessage(reopened.current!, 'pane', 'topic')).toBe(edit.message)
  expect(createTerminalGitDraft().resolve(first, '/repo').current).toBeNull()
  for (const [target, root] of [
    [{ ...first, daemon: 'other' }, '/repo'],
    [{ ...first, cwd: '/repo/a' }, '/repo'],
    [first, null],
    [first, '/repo/a'],
  ] as const) {
    const prior = panel.resolve(first, '/repo')
    prior.current = { ...edit, message: 'private' }
    const changed = panel.resolve(target, root)
    expect(changed.current).toBeNull()
    expect(changed.reviews).not.toBe(prior.reviews)
    expect(panel.resolve(first, '/repo').current).toBeNull()
  }
  panel.resolve(first, '/repo').current = edit
  panel.clear()
  expect(panel.resolve(first, '/repo').current).toBeNull()
})

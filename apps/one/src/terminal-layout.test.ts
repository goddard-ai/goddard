import { detachPinnedTerminals } from './terminal-ownership'
import { standaloneTerminalHosts, standaloneScope } from './standalone-terminal-hosts'
import { remoteSavedTerminalUses, trackStandaloneTerminals } from './remote-terminals'
import { expect, test } from 'bun:test'
import {
  forgetClosedLayoutPanes,
  readTerminalLayout,
  savedTerminalLayoutUses,
  writeTerminalLayout,
  type DesktopTerminal,
  type Layout,
} from './terminal-layout'
import { createTerminalCloseQueue } from './terminal-close-queue'
import type { WakuClient } from '@waku/client'
import { TerminalSession } from './terminal-session'
function memoryStorage(): Storage {
  const values = new Map<string, string>()
  return {
    get length() {
      return values.size
    },
    clear() {
      values.clear()
    },
    getItem(key) {
      return values.get(key) ?? null
    },
    key(index) {
      return [...values.keys()][index] ?? null
    },
    removeItem(key) {
      values.delete(key)
    },
    setItem(key, value) {
      values.set(key, value)
    },
  }
}

const owners = [{ id: 'task' }, { id: 'private', incognito: true }]
function terminal(owner?: string): DesktopTerminal {
  return {
    id: crypto.randomUUID(),
    owner,
    cwd: '/repo',
    title: 'dynamic shell text',
    customTitle: 'Build',
    pinned: true,
    exited: false,
    error: 'private output',
    shell: { workingDirectory: '/repo/sub', running: true, lastExit: 7 },
  }
}
function fixture() {
  const storage = memoryStorage()
  const a = terminal('task'),
    b = terminal('task'),
    c = terminal('task')
  const pair = { first: b.id, second: c.id, down: true }
  const group = { first: a.id, second: pair, down: false }
  const layout: Layout = { terminals: [a, b, c], groups: [group], selected: a.id, expanded: true }
  const save = () => writeTerminalLayout(storage, 'local', layout, owners)
  const read = (closing = (id: string) => false) =>
    readTerminalLayout(storage, 'local', owners, closing)
  return { storage, a, b, c, pair, group, layout, save, read }
}

test('saved terminals hold their owner and working directories before layout restoration', () => {
  const { storage, layout, save } = fixture()
  layout.terminals = [
    {
      ...layout.terminals[0]!,
      cwd: '/elsewhere',
      shell: { workingDirectory: '/worktree/sub', running: true, lastExit: null },
      deferred: true,
    },
  ]
  save()
  expect(savedTerminalLayoutUses(storage, 'local', ['task'], '/unrelated')).toBe(true)
  expect(savedTerminalLayoutUses(storage, 'local', ['other'], '/worktree')).toBe(true)
  expect(savedTerminalLayoutUses(storage, 'local', ['other'], '/worktree-other')).toBe(false)
  expect(savedTerminalLayoutUses(storage, 'other', ['task'], '/worktree')).toBe(false)
  storage.setItem(storage.key(0)!, JSON.stringify({ terminals: [{ cwd: '/other/../worktree' }] }))
  expect(() => savedTerminalLayoutUses(storage, 'local', ['task'], '/worktree')).toThrow()
  storage.setItem(storage.key(0)!, '{')
  expect(() => savedTerminalLayoutUses(storage, 'local', ['task'], '/worktree')).toThrow()
})
test('terminal opening time survives a layout restart without persisting command activity', () => {
  const { a, save, read } = fixture()
  a.openedAt = 1_700_000_000_000
  a.commandStartedAt = 1_700_000_001_000
  save()
  const restored = read().terminals[0]!
  expect(restored.openedAt).toBe(a.openedAt)
  expect(restored.commandStartedAt).toBeUndefined()
})

test('command tabs retain only presentation metadata across repeated layout restores', () => {
  const { storage, a, save, read } = fixture()
  a.command = {
    id: crypto.randomUUID(), icon: 'git_branch', name: 'Build', shell: '/custom/bash',
    script: 'echo private-script', close_on_success: true, created_by_task: 'author-task',
  }
  a.backgroundCommand = true
  save()
  const key = storage.key(0)!
  const encoded = storage.getItem(key)!
  for (const text of [a.command.id, '/custom/bash', 'private-script', 'author-task', 'close_on_success'])
    expect(encoded).not.toContain(text)
  const restored = read()
  expect(restored.terminals[0]).toMatchObject({
    commandTerminal: true, commandIcon: 'git_branch', customTitle: 'Build', resume: true,
  })
  expect(restored.terminals[0]?.command).toBeUndefined()
  expect(restored.terminals[0]?.backgroundCommand).toBeUndefined()
  writeTerminalLayout(storage, 'local', restored, owners)
  expect(read().terminals[0]?.commandIcon).toBe('git_branch')
})

test('legacy and invalid icon metadata never turn a saved pane into an executable command', () => {
  const { storage, save, read } = fixture()
  save()
  const key = storage.key(0)!
  const layout = JSON.parse(storage.getItem(key)!)
  layout.terminals[0].commandTerminal = true
  layout.terminals[1].commandIcon = 'zap'
  Object.assign(layout.terminals[2], {
    commandTerminal: true, commandIcon: 'constructor', command: { script: 'ignored' },
  })
  storage.setItem(key, JSON.stringify(layout))
  const restored = read()
  expect(restored.readOnly).toBeFalsy()
  expect(restored.terminals.map(item => item.commandTerminal)).toEqual([true, undefined, true])
  for (const item of restored.terminals) {
    expect(item.commandIcon).toBeUndefined()
    expect(item.command).toBeUndefined()
    expect(item.resume).toBe(true)
  }
})

test('a saved split keeps panes from different tasks and checkouts', () => {
  const { a, b, layout, save, read } = fixture()
  b.owner = undefined
  b.cwd = '/another-checkout'
  layout.terminals = [a, b]
  layout.groups = [{ first: a.id, second: b.id, down: false }]
  save()
  const restored = read()
  expect(restored.groups).toEqual(layout.groups)
  expect(restored.terminals.map((item) => [item.owner, item.cwd])).toEqual([
    ['task', '/repo'],
    [undefined, '/another-checkout'],
  ])
})
test('restores scoped terminal identities and nested geometry without saving output or private sessions', () => {
  const { storage, a, b, c, group, layout, save, read } = fixture()
  const hidden = terminal('private')
  layout.terminals.push(hidden, { ...terminal(), exited: true }, terminal('removed'))
  expect([...save()]).toEqual([a.id, b.id, c.id])
  const raw = storage.getItem(storage.key(0)!)!
  for (const text of [hidden.id, 'dynamic shell text', 'private output', 'lastExit', 'running'])
    expect(raw).not.toContain(text)
  expect(readTerminalLayout(storage, 'other', owners, () => false).terminals).toEqual([])
  const result = read()
  expect(result.groups).toEqual([group])
  expect(result.selected).toBe(a.id)
  expect(result.terminals[0]).toMatchObject({
    id: a.id,
    pinned: true,
    customTitle: 'Build',
    resume: true,
    shell: { workingDirectory: '/repo/sub', running: false, lastExit: null },
  })
  a.pinned = false
  save()
  expect(readTerminalLayout(storage, 'local', [], () => false).terminals).toEqual([])
})
test('a close acknowledged before catalog hydration still removes the stale pane and collapses its split', async () => {
  const { storage, a, pair, save, read } = fixture()
  save()
  const first = createTerminalCloseQueue()
  first.restore(storage, 'local')
  first.stage(a.id)
  const next = createTerminalCloseQueue()
  next.restore(storage, 'local')
  next.setClient({
    connected: true,
    request: async () => ({ type: 'ack' }),
  } as unknown as WakuClient)
  await Bun.sleep(0)
  expect(storage.length).toBe(1)
  const restored = read(next.isPending)
  expect(restored.groups).toEqual([pair])
  expect(restored.selected).toBeNull()
})
test('malformed and overlapping groups cannot claim a pane twice', () => {
  const { storage, a, b, c, save, read } = fixture()
  save()
  const key = storage.key(0)!
  const value = JSON.parse(storage.getItem(key)!)
  value.terminals.push(value.terminals[0], { id: 'invalid', cwd: '/repo' })
  value.groups = [
    { first: a.id, second: a.id, down: false },
    { first: a.id, second: b.id, down: true },
    { first: b.id, second: c.id, down: true },
  ]
  storage.setItem(key, JSON.stringify(value))
  expect(read().terminals).toHaveLength(3)
  expect(read().groups).toEqual([value.groups[1]])
})
test('partial desktop restore cannot erase a skipped terminal holding a checkout', () => {
  const { storage, a, save, read } = fixture()
  save()
  const key = storage.key(0)!
  const original = JSON.parse(storage.getItem(key)!)
  for (const damaged of [
    { id: 'invalid', cwd: '/branch' },
    { id: a.id, cwd: '/repo', directory: '/branch/sub' },
    { id: crypto.randomUUID(), cwd: '/repo', directory: '../branch' },
    { id: crypto.randomUUID(), cwd: '/branch', owner: 42 },
  ]) {
    const raw = JSON.stringify({ ...original, terminals: [...original.terminals, damaged] })
    storage.setItem(key, raw)
    const restored = read()
    expect(restored.terminals.map((item) => item.id)).toEqual(
      original.terminals.map((item: DesktopTerminal) => item.id),
    )
    expect(() => writeTerminalLayout(storage, 'local', restored, owners)).toThrow()
    expect(storage.getItem(key)).toBe(raw)
    if (damaged.directory !== '../branch' && !('owner' in damaged))
      expect(savedTerminalLayoutUses(storage, 'local', [], '/branch')).toBe(true)
  }
})

test('intentional exclusions and repaired groups still permit desktop layout saves', () => {
  const { storage, a, b, c, save, read } = fixture()
  save()
  const key = storage.key(0)!
  const raw = JSON.parse(storage.getItem(key)!)
  raw.terminals[0].owner = 'private'
  raw.groups = [{ first: c.id, second: c.id, down: false }]
  storage.setItem(key, JSON.stringify(raw))
  const restored = read((id) => id === b.id)
  expect([...writeTerminalLayout(storage, 'local', restored, owners)]).toEqual([c.id])
  expect(storage.getItem(key)).not.toContain(a.id)
  expect(storage.getItem(key)).not.toContain(b.id)
  expect(read().groups).toEqual([])
})

test('restored PTYs reattach only, detach on shutdown and close even before rendering', async () => {
  const calls: string[] = []
  const client = {
    subscribe: () => () => {},
    request: async (command: { type: string }) => {
      calls.push(command.type)
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  function session() {
    return new TerminalSession(
      client,
      crypto.randomUUID(),
      undefined,
      '/repo',
      { output() {}, exit() {}, error() {} },
      true,
    )
  }
  const live = session()
  await live.open(80, 24)
  live.detach()
  await session().close()
  expect(calls).toEqual(['resizeTerminal', 'closeTerminal'])
})

test('an existing One layout including an empty one suppresses legacy import', () => {
  const { storage, layout } = fixture()
  let reads = 0
  const read = () =>
    readTerminalLayout(
      storage,
      'local',
      owners,
      () => false,
      () => {
        reads++
        return layout
      },
    )
  expect(read()).toBe(layout)
  writeTerminalLayout(
    storage,
    'local',
    { terminals: [], groups: [], selected: null, expanded: false },
    owners,
  )
  expect(read().terminals).toEqual([])
  expect(reads).toBe(1)
})

test('a deferred legacy pane retains its sidecar reference until the new shell takes over', () => {
  const { layout, read, save } = fixture()
  const legacy = crypto.randomUUID()
  layout.terminals[0] = {
    ...layout.terminals[0],
    legacyScrollbackId: legacy,
    deferred: true,
    resume: true,
  }
  save()
  expect(read().terminals[0].legacyScrollbackId).toBe(legacy)
  layout.terminals[0] = { ...layout.terminals[0], deferred: false, resume: false }
  save()
  expect(read().terminals[0].legacyScrollbackId).toBeUndefined()
})

const host = { hostId: 'dev', transport: 'remote-terminal-v1:' + 'a'.repeat(64) }
const otherHost = { hostId: 'dev', transport: 'remote-terminal-v1:' + 'b'.repeat(64) }

test('closing a tab in a partial layout preserves damaged records and other transports', () => {
  const { storage, a, b, c, pair, save, read } = fixture()
  save()
  const key = storage.key(0)!
  const raw = JSON.parse(storage.getItem(key)!)
  const damaged = { id: 'invalid', cwd: '/branch' }
  const remote = { id: a.id, remote: host, remoteCwd: '/remote' }
  raw.terminals.push(damaged, remote)
  storage.setItem(key, JSON.stringify(raw))
  const partial = read()
  expect(partial.readOnly).toBe(true)
  forgetClosedLayoutPanes(storage, 'local', [a])
  expect(JSON.parse(storage.getItem(key)!).terminals.slice(-2)).toEqual([damaged, remote])
  expect(read().terminals.map((item) => item.id)).toEqual([b.id, c.id])
  expect(read().groups).toEqual([pair])
  expect(savedTerminalLayoutUses(storage, 'local', [], '/branch')).toBe(true)
  forgetClosedLayoutPanes(storage, 'local', [{ id: a.id, remote: otherHost }])
  expect(JSON.parse(storage.getItem(key)!).terminals.at(-1)).toEqual(remote)
  forgetClosedLayoutPanes(storage, 'local', [{ id: a.id, remote: host }])
  expect(JSON.parse(storage.getItem(key)!).terminals.at(-1)).toEqual(damaged)
})

test('standalone remote layouts round trip without exposing remote roots to local launchers', () => {
  const storage = memoryStorage()
  const local = terminal()
  const remote = {
    ...terminal(),
    remote: host,
    cwd: '/server',
    shell: { ...local.shell, workingDirectory: '/server/sub' },
  }
  const layout = {
    terminals: [remote, local],
    groups: [{ first: remote.id, second: local.id, down: false }],
    selected: remote.id,
    expanded: true,
  }
  writeTerminalLayout(storage, 'local', layout, [])
  const raw = JSON.parse(storage.getItem(storage.key(0)!)!)
  expect(raw.terminals[0].cwd).toBeUndefined()
  expect(
    readTerminalLayout(storage, 'local', [], () => false).terminals.map((item) => item.id),
  ).toEqual([local.id])
  const restored = readTerminalLayout(
    storage,
    'local',
    [],
    () => false,
    undefined,
    () => false,
  )
  expect(restored.terminals[0]).toMatchObject({
    remote: host,
    cwd: '/server',
    resume: true,
    shell: { workingDirectory: '/server/sub' },
  })
  expect(restored.groups).toEqual([])
  expect(restored.selected).toBe(remote.id)
  expect(
    readTerminalLayout(
      storage,
      'local',
      [],
      () => false,
      undefined,
      (route, id) => route.transport === host.transport && id === remote.id,
    ).selected,
  ).toBeNull()
  raw.terminals[0].remote.transport = 'bad'
  raw.terminals[0].cwd = '/should-not-open'
  storage.setItem(storage.key(0)!, JSON.stringify(raw))
  expect(
    readTerminalLayout(
      storage,
      'local',
      [],
      () => false,
      undefined,
      () => false,
    ).terminals.map((item) => item.id),
  ).toEqual([local.id])
})

test('remote panes hold archive cleanup only for the matching transport, before and after restore', () => {
  const storage = memoryStorage()
  const scope = JSON.stringify(['local', 'default'])
  const remote = { ...terminal(), remote: host }
  const untrack = trackStandaloneTerminals([remote])
  try {
    expect(remoteSavedTerminalUses(storage, host.transport, [], '/repo')).toBe(true)
    expect(remoteSavedTerminalUses(storage, otherHost.transport, [], '/repo')).toBe(false)
  } finally {
    untrack()
  }
  expect(remoteSavedTerminalUses(storage, host.transport, [], '/repo')).toBe(false)
  writeTerminalLayout(
    storage,
    scope,
    { terminals: [remote], groups: [], selected: null, expanded: true },
    [],
  )
  expect(remoteSavedTerminalUses(storage, host.transport, [], '/repo/sub')).toBe(true)
  expect(remoteSavedTerminalUses(storage, otherHost.transport, [], '/repo')).toBe(false)
  expect(savedTerminalLayoutUses(storage, scope, [], '/repo')).toBe(false)
})

test('a pending close cannot follow a reused host name, even across restart', async () => {
  const storage = memoryStorage()
  const id = crypto.randomUUID()
  const first = standaloneTerminalHosts(
    () => storage,
    () => {},
  )
  expect(first.queue(host).stage(id)).toBe(true)
  first.dispose()
  const closed: string[] = []
  const routes = standaloneTerminalHosts(
    () => storage,
    () => {},
  )
  const conn = (name: string) =>
    ({
      connected: true,
      request: async (command: { type: string }, target: string) => {
        closed.push([name, command.type, target].join('/'))
        return { type: 'ack' }
      },
    }) as unknown as WakuClient
  let client = conn('other'),
    identity = {},
    transport = otherHost.transport
  const remotes = {
    clientFor: () => client,
    identityFor: () => identity,
    terminalScopeFor: async () => transport,
  }
  routes.refresh(remotes, ['dev'])
  await Promise.resolve()
  expect(routes.client(host)).toBeNull()
  expect(routes.client(otherHost)).toBe(client)
  expect(closed).toEqual([])
  expect(standaloneScope(host)).not.toBe(standaloneScope(otherHost))
  identity = {}
  expect(routes.client(otherHost)).toBeNull()
  transport = host.transport
  client = conn('original')
  routes.refresh(remotes, ['dev'])
  await Promise.resolve()
  await Promise.resolve()
  expect(routes.client(host)).toBe(client)
  expect(closed).toEqual(['original/closeTerminal/' + id])
  expect(routes.queue(host).isPending(id)).toBe(true)
  expect(storage.length).toBe(0)
  routes.dispose()
})

test('late transport resolution cannot rebind an old terminal to a replacement client', async () => {
  const routes = standaloneTerminalHosts(
    () => null,
    () => {},
  )
  let release!: (scope: string) => void
  const old = new Promise<string>((resolve) => {
    release = resolve
  })
  let identity = {},
    client = { connected: true } as WakuClient
  const remotes = {
    identityFor: () => identity,
    clientFor: () => client,
    terminalScopeFor: () => old,
  }
  routes.refresh(remotes, ['dev'])
  client = { connected: true } as WakuClient
  identity = {}
  routes.refresh({ ...remotes, terminalScopeFor: async () => otherHost.transport }, ['dev'])
  release(host.transport)
  await Promise.resolve()
  expect(routes.client(host)).toBeNull()
  expect(routes.client(otherHost)).toBe(client)
  routes.refresh(null, [])
  expect(routes.client(otherHost)).toBeNull()
  routes.dispose()
})

test('archiving the oldest pinned pane releases its full split without persisting the bridge owner', () => {
  const { storage, layout, a, b, c } = fixture()
  b.pinned = false
  c.pinned = false
  c.commandTerminal = true
  layout.groups = [{ first: b.id, second: { first: a.id, second: c.id, down: true }, down: false }]
  const archived = new Map([['task', { id: 'task', archived_at: 0 }]])
  const panes = detachPinnedTerminals(layout.terminals, layout.groups, archived, new Set())
  expect(panes.map(p => p.id)).toEqual([a.id, b.id, c.id])
  expect(panes.every(p => p.owner === undefined && p.bridgeOwner === 'task')).toBe(true)
  expect(panes[0]!.shell).toBe(a.shell)
  expect(detachPinnedTerminals(panes, layout.groups, new Map(), new Set())).toBe(panes)
  writeTerminalLayout(storage, 'local', { ...layout, terminals: panes }, [])
  expect(storage.getItem(storage.key(0)!)).not.toContain('bridgeOwner')
  const restored = readTerminalLayout(storage, 'local', [], () => false)
  expect(restored.groups).toEqual(layout.groups)
  expect(restored.selected).toBe(a.id)
  expect(restored.terminals[0]?.pinned).toBe(true)
  expect(restored.terminals[2]?.commandTerminal).toBe(true)
  expect(restored.terminals.every(p => p.resume && !p.owner && !p.bridgeOwner)).toBe(true)
})

test('only a public pinned anchor releases panes when its task disappears', () => {
  const { layout, a, b, c } = fixture()
  const previous = new Set(['task'])
  const detach = (tasks: typeof owners, known = previous) =>
    detachPinnedTerminals(layout.terminals, layout.groups, new Map(tasks.map(t => [t.id, t])), known)
  expect(detach(owners)).toBe(layout.terminals)
  expect(detach([], new Set())).toBe(layout.terminals)
  expect(detach([{ id: 'task', incognito: true }])).toBe(layout.terminals)
  a.pinned = false
  expect(detach([])).toBe(layout.terminals)
  a.pinned = true
  c.owner = 'private'
  const next = detach([{ id: 'private', incognito: true }])
  expect(next.map(p => p.owner)).toEqual([undefined, undefined, 'private'])
  expect(next[1]?.id).toBe(b.id)
  expect(next[2]).toBe(c)
})

test('a public pinned split survives offline task deletion with no command replay', () => {
  const { a, b, c, layout, storage, save } = fixture()
  b.pinned = false
  c.pinned = false
  c.commandTerminal = true
  layout.groups = [{ first: b.id, second: { first: a.id, second: c.id, down: true }, down: false }]
  const unpinned = terminal('task')
  unpinned.pinned = false
  layout.terminals.push(unpinned)
  save()
  const restored = readTerminalLayout(storage, 'local', [], () => false)
  expect(restored.terminals.map((pane) => pane.id)).toEqual([a.id, b.id, c.id])
  expect(restored.groups).toEqual(layout.groups)
  expect(restored.selected).toBe(a.id)
  expect(restored.terminals[2]?.commandTerminal).toBe(true)
  expect(
    restored.terminals.every(
      (pane) => !pane.owner && pane.resume && pane.detached === 'task-removed',
    ),
  ).toBe(true)
  writeTerminalLayout(storage, 'local', restored, [])
  expect(readTerminalLayout(storage, 'local', [], () => false)).toEqual(restored)
})

test('offline pins cannot bypass private owners, pending closes or missing group evidence', () => {
  const { a, b, c, storage, save } = fixture()
  save()
  const key = storage.key(0)!
  const raw = JSON.parse(storage.getItem(key)!)
  const hidden = readTerminalLayout(
    storage,
    'local',
    [{ id: 'task', incognito: true }],
    () => false,
  )
  expect(hidden.terminals).toEqual([])
  const closed = readTerminalLayout(storage, 'local', [], (id) => id === b.id)
  expect(closed.terminals.map((pane) => pane.id)).toEqual([a.id, c.id])
  expect(closed.groups).toEqual([{ first: a.id, second: c.id, down: false }])
  raw.terminals[0].pinnedGroup = c.id
  storage.setItem(key, JSON.stringify(raw))
  expect(readTerminalLayout(storage, 'local', [], () => false).terminals).toEqual([])
  for (const pane of raw.terminals) delete pane.pinnedGroup
  storage.setItem(key, JSON.stringify(raw))
  expect(readTerminalLayout(storage, 'local', [], () => false).terminals).toEqual([])
})

test('pending anchor closure keeps the oldest surviving pane pinned in the original slot', () => {
  const { a, b, c, storage, layout, save } = fixture()
  const unrelated = terminal()
  b.pinned = c.pinned = unrelated.pinned = false
  layout.terminals.splice(1, 0, unrelated)
  layout.groups = [{ first: c.id, second: { first: a.id, second: b.id, down: true }, down: false }]
  save()
  for (const catalog of [owners, []]) {
    const restored = readTerminalLayout(storage, 'local', catalog, (id) => id === a.id)
    expect(restored.terminals.map((pane) => pane.id)).toEqual([b.id, unrelated.id, c.id])
    expect(restored.terminals[0]?.pinned).toBe(true)
    expect(restored.terminals[0]?.owner).toBe(catalog.length ? 'task' : undefined)
    expect(restored.groups).toEqual([{ first: c.id, second: b.id, down: false }])
    const last = readTerminalLayout(storage, 'local', catalog, (id) => id === a.id || id === b.id)
    expect(last.terminals.map((pane) => pane.id)).toEqual([c.id, unrelated.id])
    expect(last.terminals[0]?.pinned).toBe(true)
    expect(last.groups).toEqual([])
    const closed = readTerminalLayout(storage, 'local', catalog, (id) => id !== unrelated.id)
    expect(closed.terminals.map((pane) => pane.id)).toEqual([unrelated.id])
    expect(closed.terminals[0]?.pinned).toBe(false)
  }
})

test('a partial layout promotes the confirmed sibling without rewriting unrelated records', () => {
  const { a, b, c, storage, layout, save, pair } = fixture()
  b.pinned = c.pinned = false
  const unrelated = terminal()
  layout.terminals.splice(1, 0, unrelated)
  save()
  const key = storage.key(0)!
  const raw = JSON.parse(storage.getItem(key)!)
  const damaged = { id: 'broken', cwd: '/work', pinnedGroup: a.id }
  const other = { id: b.id, remote: host, remoteCwd: '/server', pinnedGroup: a.id }
  raw.terminals.push(damaged, other)
  storage.setItem(key, JSON.stringify(raw))
  forgetClosedLayoutPanes(storage, 'local', [a], [a, b, c])
  const saved = JSON.parse(storage.getItem(key)!)
  expect(saved.terminals.slice(-2)).toEqual([damaged, other])
  expect(saved.terminals[0]).toMatchObject({ id: b.id, pinned: true, pinnedGroup: b.id })
  const restored = readTerminalLayout(storage, 'local', [], () => false)
  expect(restored.readOnly).toBe(true)
  expect(restored.terminals.map((pane) => pane.id)).toEqual([b.id, unrelated.id, c.id])
  expect(restored.groups).toEqual([pair])
})

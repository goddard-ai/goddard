import { expect, test } from 'bun:test'
import {
  readTerminalLayout,
  savedTerminalLayoutUses,
  writeTerminalLayout,
  type DesktopTerminal,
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
  const layout = { terminals: [a, b, c], groups: [group], selected: a.id, expanded: true }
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

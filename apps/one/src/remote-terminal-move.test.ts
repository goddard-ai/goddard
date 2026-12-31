import { expect, test } from 'bun:test'
import type { CustomCommand, WakuClient } from '@waku/client'
import {
  forgetRemoteDock,
  persistRemoteTerminalMove,
  rememberRemoteDock,
  remoteDockMoveOnVisit,
} from './remote-terminal-move'
import { remoteDock } from './remote-terminals'
import { readTerminalLayout, type Layout } from './terminal-layout'
import { paneIds } from './terminal-panes'

const empty: Layout = { terminals: [], groups: [], selected: null, expanded: true }
function fixture() {
  const identity = {}
  const client = { connected: true } as WakuClient
  const host = { hostId: 'ssh', transport: 'remote-terminal-v1:' + 'a'.repeat(64) }
  const from = { identity, client, host, task: 'task', cwd: '/old' }
  const to = { ...from, cwd: '/new' }
  const source = remoteDock(identity, 'task', '/old')
  const destination = remoteDock(identity, 'task', '/new')
  source.open()
  const a = source.state.selected
  source.open(a, true)
  const b = source.state.selected
  source.open(b)
  const c = source.state.selected
  source.state.zoom = a
  source.open(a)
  const d = source.state.selected
  for (const pane of source.state.panes) {
    pane.started = true
    source.followers.set(pane.id, () => pane.id === a || pane.id === d)
  }
  source.state.panes[1]!.shell.workingDirectory = '/old/sub'
  source.state.panes[2]!.shell.running = true
  source.select(d)
  const values = new Map<string, string>()
  const scope = JSON.stringify([host.transport, 'task', '/old'])
  const storage = {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => values.set(key, value),
  } as unknown as Storage
  source.saveLayout(storage, scope)
  rememberRemoteDock(from)
  return { from, to, source, destination, a, b, c, d, storage, scope, values }
}

test('a verified SSH checkout move preserves used PTYs and splits, replacing only untouched panes', () => {
  const f = fixture()
  const move = remoteDockMoveOnVisit(f.to)!
  expect(move.retire).toEqual([f.a, f.d])
  expect(move.detached.map((p) => p.id)).toEqual([f.b, f.c])
  expect(move.detached[0]).toMatchObject({
    cwd: '/old',
    remote: f.from.host,
    resume: true,
    detached: 'workspace-changed',
    shell: { workingDirectory: '/old/sub' },
  })
  expect(move.detached[1]?.shell.running).toBe(true)
  expect(paneIds(move.groups[0]!)).toEqual([f.b, f.c])
  expect(f.source.state.panes).toHaveLength(4)
  persistRemoteTerminalMove(f.storage, 'desktop', empty, [], move)
  move.commit()
  expect(f.source.state.panes).toHaveLength(0)
  const { panes, groups, selected, visible } = f.destination.state
  expect(panes).toHaveLength(2)
  expect(panes.every((p) => !move.ids.has(p.id) && !p.started && p.cwd === '/new')).toBe(true)
  expect(selected).toBe(panes[1]?.id)
  expect(visible).toBe(true)
  expect(paneIds(groups[0]!)).toEqual(panes.map((p) => p.id))
  const restored = readTerminalLayout(
    f.storage,
    'desktop',
    [],
    () => false,
    undefined,
    () => false,
  )
  expect(restored.terminals.map((p) => p.id)).toEqual([f.b, f.c])
  expect(
    restored.terminals.every(
      (p) => p.remote?.transport === f.from.host.transport && p.resume && !p.owner,
    ),
  ).toBe(true)
  expect(restored.groups).toEqual(move.groups)
  expect(
    readTerminalLayout(f.storage, f.scope, { owner: 'task', cwd: '/old' }, () => false).terminals,
  ).toEqual([])
  expect(remoteDockMoveOnVisit(f.to)).toBeUndefined()
})

test('SSH command tabs carry display metadata only and unstarted or closing panes stay behind', () => {
  const f = fixture()
  f.source.state.panes[0]!.closing = true
  f.source.state.panes[1]!.started = false
  f.source.state.panes[2]!.exited = true
  f.source.state.panes[3]!.command = {
    id: 'one',
    name: 'Build',
    script: 'do not replay',
  } as CustomCommand
  const move = remoteDockMoveOnVisit(f.to)!
  expect([...move.ids]).toEqual([f.d])
  expect(move.retire).toEqual([])
  expect(move.detached[0]?.commandTerminal).toBe(true)
  expect(move.detached[0]?.command).toBeUndefined()
  persistRemoteTerminalMove(f.storage, 'desktop', empty, [], move)
  expect([...f.values.values()].join('')).not.toContain('do not replay')
  move.commit()
  expect(f.source.state.panes.map((p) => p.id)).toEqual([f.a, f.b, f.c])
  expect(f.destination.state.panes).toHaveLength(0)
})

test('an SSH move cannot cross unverified clients, host edits, transports or task IDs', () => {
  const { from, to, source } = fixture()
  for (const change of [
    { identity: {} },
    { client: { connected: true } as WakuClient },
    { host: { ...to.host, hostId: 'elsewhere' } },
    { host: { ...to.host, transport: 'another' } },
    { task: 'other' },
    { cwd: '/old' },
  ]) {
    expect(remoteDockMoveOnVisit({ ...to, ...change })).toBeUndefined()
  }
  Object.assign(from.client, { connected: false })
  expect(remoteDockMoveOnVisit(to)).toBeUndefined()
  expect(source.state.panes).toHaveLength(4)
})

test('failed layout writes and duplicate IDs cannot retire remote panes', () => {
  for (const failure of ['desktop', 'source', 'duplicate']) {
    const f = fixture()
    const move = remoteDockMoveOnVisit(f.to)!
    const save = f.storage.setItem
    f.storage.setItem = (key, value) => {
      if (key.endsWith(encodeURIComponent(failure === 'source' ? f.scope : 'desktop')))
        throw new Error('full')
      save(key, value)
    }
    const layout = failure === 'duplicate' ? { ...empty, terminals: move.detached } : empty
    expect(() => persistRemoteTerminalMove(f.storage, 'desktop', layout, [], move)).toThrow(
      failure === 'duplicate' ? 'already present' : 'full',
    )
    expect(f.source.state.panes).toHaveLength(4)
    expect(f.destination.state.panes).toHaveLength(0)
    expect(
      readTerminalLayout(
        f.storage,
        'desktop',
        [],
        () => false,
        undefined,
        () => false,
      ).terminals,
    ).toHaveLength(0)
    expect(
      readTerminalLayout(f.storage, f.scope, { owner: 'task', cwd: '/old' }, () => false).terminals,
    ).toHaveLength(4)
  }
})

test('returning to a moved SSH task recovers the original split without retiring unmounted shells', () => {
  const f = fixture()
  forgetRemoteDock(f.from.identity, f.from.task)
  expect(remoteDockMoveOnVisit(f.to)).toBeUndefined()
  rememberRemoteDock(f.from)
  f.source.followers.clear()
  rememberRemoteDock({ ...f.from, task: 'other' })
  expect(remoteDockMoveOnVisit(f.from)).toBeUndefined()
  const move = remoteDockMoveOnVisit(f.to)!
  expect(move.retire).toEqual([])
  expect(move.detached.map((pane) => pane.id)).toEqual([f.a, f.b, f.c, f.d])
  expect(move.groups).toEqual(f.source.state.groups)
  persistRemoteTerminalMove(f.storage, 'desktop', empty, [], move)
  move.commit()
  rememberRemoteDock(f.to)
  expect(remoteDockMoveOnVisit(f.to)).toBeUndefined()
  expect(f.source.state.panes).toHaveLength(0)
  expect(f.destination.state.panes).toHaveLength(0)
})

test('remembered SSH docks cannot transfer across clients, edited hosts or a private visit', () => {
  const { from, to } = fixture()
  rememberRemoteDock(from)
  const client = { connected: true } as WakuClient
  expect(remoteDockMoveOnVisit({ ...to, client })).toBeUndefined()
  expect(remoteDockMoveOnVisit({ ...to, identity: {} })).toBeUndefined()
  expect(remoteDockMoveOnVisit({ ...to, task: 'other' })).toBeUndefined()
  expect(remoteDockMoveOnVisit(to)?.retire).toHaveLength(2)
  forgetRemoteDock(from.identity, from.task)
  expect(remoteDockMoveOnVisit(to)).toBeUndefined()
})

import { expect, test } from 'bun:test'
import type { AgentSession, WakuClient } from '@waku/client'
import { codeBlockCommand } from './code-block-command'
import type { Message } from '@waku/client'
import { rushCheckout } from './rush-checkout'
import { prepareRushAction } from './rush-transcript-action'

function fixture(remote: boolean) {
  const task = {
    id: 'rush',
    project_id: 'p',
    history_generation: 4,
    workspace: { kind: 'worktree', path: '/work', baseBranch: 'main' },
  } as AgentSession
  const client = { connected: true } as WakuClient
  const key = remote ? JSON.stringify(['east', task.id]) : task.id
  const target = { key, task, client, identity: client, enabled: true }
  const catalog = { sessions: [task], projects: [{ id: 'p', path: '/repo' }] }
  const checkout = rushCheckout(
    task,
    remote ? { hostId: 'east' } : { daemon: 'local' },
    () => catalog,
  )
  const request = {
    id: 'review',
    client,
    cwd: '/work',
    path: 'src/file with spaces.ts',
    source: { lastTurn: { session_id: task.id, turn_id: 'older', turn_count: 3 } },
  }
  return { target, task, client, checkout, catalog, request, key }
}

test('Rush opens the chosen historical turn and file only on its own local or remote task', () => {
  for (const remote of [false, true]) {
    const { target, checkout, client, task, request, key } = fixture(remote)
    for (const path of [request.path, undefined]) {
      const action = { kind: 'review' as const, request: { ...request, path } }
      const pending = () => prepareRushAction(target, checkout, action)!
      expect(pending().take(key, client, task, '/work')).toBe(action)
      expect(pending().take('covered', client, task, '/work')).toBeNull()
      expect(pending().take(key, client, { ...task, id: 'covered' }, '/work')).toBeNull()
    }
  }
})

test('Rush rejects replaced hosts, stale history, and moved checkouts before review', () => {
  const { target, checkout, client, task, request, key, catalog } = fixture(true)
  const other = { connected: true } as WakuClient
  const prepare = (click = request) =>
    prepareRushAction(target, checkout, { kind: 'review', request: click })
  expect(prepare({ ...request, client: other })).toBeNull()
  expect(prepare({ ...request, cwd: '/other' })).toBeNull()
  expect(prepare()!.take(key, other, task, '/work')).toBeNull()
  expect(prepare()!.take(key, client, { ...task, history_generation: 5 }, '/work')).toBeNull()
  expect(prepare()!.take(key, client, task, '/other')).toBeNull()
  const pending = prepare()!
  catalog.projects[0]!.path = '/new'
  expect(pending.take(key, client, task, '/work')).toBeNull()
  expect(prepare()).toBeNull()
})

test('Rush Run carries the original command once and never replays a missed selection', () => {
  for (const remote of [false, true]) {
    const { target, checkout, client, task, key } = fixture(remote)
    const code = 'echo hello'
    const action = {
      kind: 'run' as const,
      command: codeBlockCommand('bash', code)!,
      code,
      message: { id: 'message' } as Message,
    }
    const pending = prepareRushAction(target, checkout, action)!
    expect(pending.take(key, client, task, '/work')).toBe(action)
    expect(pending.take(key, client, task, '/work')).toBeNull()
    const stale = prepareRushAction(target, checkout, action)!
    expect(stale.take(key, client, task, '/other')).toBeNull()
    expect(stale.take(key, client, task, '/work')).toBeNull()
    const rewound = prepareRushAction(target, checkout, action)!
    expect(rewound.take(key, client, { ...task, history_generation: 8 }, '/work')).toBeNull()
  }
})

test('Rush file requests cannot cross a checkout or a remote client with an identical path', () => {
  const { target, checkout, client, task, key } = fixture(true)
  const action = {
    kind: 'file' as const,
    standalone: false,
    target: { path: 'src/a.ts', source: 'worktree' as const, root: '/work' },
  }
  const pending = () => prepareRushAction(target, checkout, action)!
  expect(pending().take(key, client, task, '/work')).toBe(action)
  expect(pending().take(key, { connected: true } as WakuClient, task, '/work')).toBeNull()
  expect(pending().take(key, client, task, '/other')).toBeNull()
  expect(
    prepareRushAction(target, checkout, {
      ...action,
      target: { ...action.target, root: '/different' },
    }),
  ).toBeNull()
})

test('Rush background details keep the original task and runtime across a remote visit', () => {
  const { target, checkout, client, task, key } = fixture(true)
  const item = {
    title: 'build',
    key: { kind: 'process' as const, providerId: 'build-1' },
    status: 'running' as const,
    background: true,
    canStop: true,
    startedAtMs: 1,
    updatedAtMs: 2,
    outputTruncated: false,
  }
  const action = { kind: 'work' as const, runtimeId: 'original-runtime', item }
  const pending = () => prepareRushAction(target, checkout, action)!
  expect(pending().take(key, client, task, '/work')).toBe(action)
  expect(pending().take('covered', client, task, '/work')).toBeNull()
  expect(pending().take(key, { connected: true } as WakuClient, task, '/work')).toBeNull()
})

test('Rush opens pasted text once on the original daemon and invalidates it on a privacy change', () => {
  for (const remote of [false, true]) {
    const { target, checkout, client, task, key } = fixture(remote)
    const attachment = {
      name: 'paste.txt',
      path: '/paste',
      mention: 'paste',
      is_dir: false,
      is_image: false,
      blob_reference: 'blob',
      pasted_text_preview: 'preview',
    }
    const action = { kind: 'paste' as const, attachment }
    const prepare = () => prepareRushAction(target, checkout, action)!
    expect(
      prepareRushAction(target, checkout, {
        kind: 'paste',
        attachment: { ...attachment, blob_reference: '' },
      }),
    ).toBeNull()
    expect(prepare().take('covered', client, task, '/work')).toBeNull()
    expect(prepare().take(key, { connected: true } as WakuClient, task, '/work')).toBeNull()
    const pending = prepare()
    expect(pending.take(key, client, task, '/work')).toBe(action)
    expect(pending.take(key, client, task, '/work')).toBeNull()
    task.incognito = true
    expect(pending.current()).toBe(false)
  }
})

test('Rush transfers draft paste snapshots only to the owning task and client', () => {
  for (const remote of [false, true]) {
    const { target, checkout, client, task, key } = fixture(remote)
    const action = { kind: 'paste' as const, attachment: { revision: 'one', text: 'snapshot' } }
    const prepare = () => prepareRushAction(target, checkout, action)!
    expect(prepare().take('other', client, task, '/work')).toBeNull()
    expect(prepare().take(key, client, task, '/work')).toBe(action)
  }
})

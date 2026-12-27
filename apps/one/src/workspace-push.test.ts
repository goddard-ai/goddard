import { landingFollowUp, offerLandedPush } from './landing-follow-up'
import { expect, test } from 'bun:test'
import type { AgentSession, WakuClient } from '@waku/client'
import { emptyPushDraft } from './composer-drafts'
import { pushWorkspaceBranch } from './workspace-push'
import { paletteGit } from './palette-git'

function fixture() {
  const calls: { type: string; cwd?: string; base?: string }[] = []
  const task = { id: 'task', project_id: 'project', workspace: { kind: 'local' } } as AgentSession
  const state = {
    active: true,
    ahead: 1,
    behind: 0,
    tracked: true,
    head: 'abc',
    base: 'main',
    landed: ['old', 'release'],
    afterInspect: () => {},
    disconnect: () => {},
  }
  const client = {
    connected: true,
    subscribeConnectionState(listener: (state: string) => void) {
      state.disconnect = () => listener('disconnected')
      return () => {}
    },
    async request(request: any) {
      const op = request.operation ?? request
      calls.push(op)
      const reply = (result: unknown) => ({ type: 'workspace', result })
      switch (op.type) {
        case 'hydrateSession':
          return {
            type: 'session',
            session: {
              ...task,
              detail_loaded: true,
              messages: state.landed.map((base) => ({ notice: { type: 'landed', base } })),
              workspace: { ...task.workspace, baseBranch: state.base },
            },
          }
        case 'basePushState':
          return reply({
            type: 'basePushState',
            state: { upstream: state.tracked ? 'origin/' + op.base : null, ahead: state.ahead },
          })
        case 'pushBase':
          return reply({ type: 'pushBase', outcome: { pushed: { base: op.base, upstream: 'origin/' + op.base } } })
        case 'inspectGitPanel': {
          const snapshot = {
            head: state.head,
            branch: 'topic',
            can_push: true,
            upstream: state.tracked
              ? { name: 'origin/topic', ahead: state.ahead, behind: state.behind }
              : null,
            unstaged: [{ path: 'dirty' }],
          }
          state.afterInspect()
          return reply({ type: 'gitPanel', snapshot })
        }
        case 'push':
          return reply({ type: 'ack' })
        default:
          throw new Error(op.type)
      }
    },
  } as unknown as WakuClient
  return {
    client,
    task,
    state,
    calls,
    run: () => pushWorkspaceBranch(client, task, '/repo', () => state.active),
  }
}

test('local shortcut requires an empty composer including non-text content', () => {
  expect(emptyPushDraft({ text: '   ' })).toBeTrue()
  expect(emptyPushDraft({ text: 'draft' })).toBeFalse()
  expect(emptyPushDraft({ attachments: [{}] })).toBeFalse()
  expect(emptyPushDraft({ annotations: [{}] })).toBeFalse()
})

test('local push rechecks outgoing commits while allowing uncommitted files', async () => {
  const { calls, run } = fixture()
  expect(await run()).toBe('Push completed.')
  expect(calls.map((op) => op.type)).toEqual(['inspectGitPanel', 'inspectGitPanel', 'push'])
  expect(calls.at(-1)).toEqual({ type: 'push', cwd: '/repo' })
  for (const change of [{ ahead: 0 }, { behind: 1 }, { tracked: false }]) {
    const f = fixture()
    Object.assign(f.state, change)
    await f.run()
    expect(f.calls.map((op) => op.type)).toEqual(['inspectGitPanel'])
  }
})

test('a branch falling behind between inspections is never pushed', async () => {
  const { state, calls, run } = fixture()
  state.afterInspect = () => {
    state.behind = 1
  }
  await expect(run()).rejects.toThrow('Upstream changed.')
  expect(calls.some((op) => op.type === 'push')).toBeFalse()
})

test('a changed commit or navigation cancels publication', async () => {
  const f = fixture()
  f.state.afterInspect = () => {
    f.state.head = 'other'
  }
  await expect(f.run()).rejects.toThrow('commit changed')
  f.state.afterInspect = () => {
    f.state.active = false
  }
  await f.run()
  expect(f.calls.some((op) => op.type === 'push')).toBeFalse()
})

test('worktree push hydrates the last landing before falling back to its base', async () => {
  const { task, state, calls, run } = fixture()
  task.workspace = { kind: 'worktree', path: '/repo', name: 'topic', baseBranch: 'main' }
  expect(await run()).toBe('Pushed release to origin/release')
  expect(calls.at(-1)).toEqual({ type: 'pushBase', cwd: '/repo', base: 'release' })
  state.landed = []
  await run()
  expect(calls.at(-1)).toEqual({ type: 'pushBase', cwd: '/repo', base: 'main' })
  state.tracked = false
  expect(await run()).toContain('does not track')
  state.base = 'unexpected'
  await expect(run()).rejects.toThrow('checkout changed')
  expect(calls.filter((op) => op.type === 'pushBase')).toHaveLength(2)
})

test('the palette checkout lock blocks concurrent shortcuts and reconnects cancel dispatch', async () => {
  const { client, task, state, calls } = fixture()
  const original = Object.getOwnPropertyDescriptor(globalThis, 'localStorage')
  try {
    Object.defineProperty(globalThis, 'localStorage', {
      value: { getItem: () => null },
      configurable: true,
    })
    const git = paletteGit(
      task,
      client,
      'host',
      '/repo',
      () => true,
      () => {},
      () => {},
      () => {},
    )!
    state.afterInspect = () => state.disconnect()
    await Promise.all([git.pushBase(() => true), git.pushBase(() => true)])
    expect(calls.map((op) => op.type)).toEqual(['inspectGitPanel'])
    state.afterInspect = () => {
      state.active = false
    }
    await git.pushBase(() => state.active)
    expect(calls.map((op) => op.type)).toEqual(['inspectGitPanel', 'inspectGitPanel'])
    state.afterInspect = () => {}
    await git.pushBase(() => true)
    expect(calls.at(-1)?.type).toBe('push')
  } finally {
    if (original) Object.defineProperty(globalThis, 'localStorage', original)
    else Reflect.deleteProperty(globalThis, 'localStorage')
  }
})

test('a fresh follow-up uses the confirmed landing base before its receipt becomes visible', async () => {
  const { client, task, calls, state } = fixture()
  task.workspace = { kind: 'worktree', path: '/repo', name: 'topic', baseBranch: 'main' }
  const owner = { daemon: 'east', taskId: task.id, cwd: '/repo', historyGeneration: 0, incognito: false }
  const slot = landingFollowUp(client)
  const push = () => pushWorkspaceBranch(client, task, owner.cwd, () => true, slot.offer!)
  offerLandedPush(client, owner, 'fresh')
  await push()
  expect(calls.at(-1)).toEqual({ type: 'pushBase', cwd: '/repo', base: 'fresh' })
  expect(slot.offer?.phase).toBe('archive')
  offerLandedPush(client, owner, 'fresh')
  state.ahead = 0
  await push()
  expect(slot.offer?.phase).toBe('archive')
  offerLandedPush(client, owner, 'fresh')
  state.tracked = false
  await push()
  expect(slot.offer).toBeNull()
  expect(calls.filter(op => op.type === 'pushBase')).toHaveLength(1)
})

test('worktree push results use the desktop language and original landing target', async () => {
  const { client, task, state } = fixture()
  task.workspace = { kind: 'worktree', path: '/repo', name: 'topic', baseBranch: 'main' }
  const run = () => pushWorkspaceBranch(client, task, '/repo', () => true, undefined, 'zh-CN')
  expect(await run()).toBe('已将 release 推送到 origin/release')
  state.ahead = 0
  expect(await run()).toBe('release 已与 origin/release 保持一致')
})

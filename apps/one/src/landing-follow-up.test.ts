import { expect, test } from 'bun:test'
import type { AgentSession, WakuClient } from '@waku/client'
import { beginGitOperation } from './git-operation'
import { pushLandedBase } from './landed-push-action'
import {
  acceptArchive,
  beginFollowUpPush,
  clearLandingFollowUp,
  landingFollowUp,
  matchesFollowUp,
  offerLandedPush,
} from './landing-follow-up'

const owner = { daemon: 'east', taskId: 'a', cwd: '/wt', historyGeneration: 4, incognito: false }
const checkout = JSON.stringify([owner.daemon, owner.cwd])
const base = 'release'
const upstream = 'origin/release'
function fixture() {
  const client = { connected: true } as WakuClient
  offerLandedPush(client, owner, base)
  return { client, slot: landingFollowUp(client) }
}

test('the suggestion stays with its transport, task, checkout, privacy and history generation', () => {
  const { slot } = fixture()
  const task = {
    id: 'a',
    workspace: { kind: 'worktree', path: owner.cwd },
    history_generation: 4,
  } as AgentSession
  expect(landingFollowUp({} as WakuClient).offer).toBeNull()
  expect(matchesFollowUp(task, slot.offer!)).toBe(true)
  for (const change of [
    { id: 'b' },
    { archived_at: 1 },
    { incognito: true },
    { history_generation: 5 },
    { workspace: { ...task.workspace, path: '/another' } },
    { workspace: { ...task.workspace, adoptedBy: 'b' } },
  ]) {
    expect(matchesFollowUp({ ...task, ...change } as AgentSession, slot.offer!)).toBe(false)
  }
})

test('queueing Archive during a push waits for confirmation and checkout release', async () => {
  const { client, slot } = fixture()
  const release = beginGitOperation(checkout)!
  const settle = beginFollowUpPush(client, owner.cwd, base)!
  let calls = 0
  const click = { ...slot.offer! }
  acceptArchive(client, click, () => {
    calls++
    return true
  })
  acceptArchive(client, click, () => {
    throw new Error('duplicated')
  })
  expect(slot.offer?.phase).toBe('queued')
  settle(true)
  await Promise.resolve()
  expect(calls).toBe(0)
  release()
  await Promise.resolve()
  expect(calls).toBe(1)
  expect(slot.offer).toBeNull()
})

test('a new landing, prompt or changed selection cannot archive a stale task', async () => {
  for (const reason of ['landing', 'prompt', 'navigation']) {
    const { client, slot } = fixture()
    expect(beginFollowUpPush(client, owner.cwd, 'another')).toBeUndefined()
    const settle = beginFollowUpPush(client, owner.cwd, base)!
    let calls = 0
    acceptArchive(client, { ...slot.offer! }, () => {
      calls++
      return false
    })
    if (reason === 'landing') offerLandedPush(client, owner, 'another')
    if (reason === 'prompt') clearLandingFollowUp(client, owner.taskId)
    settle(true)
    await Promise.resolve()
    expect(calls).toBe(reason === 'navigation' ? 1 : 0)
    expect(slot.offer?.phase).toBe(
      reason === 'landing' ? 'push' : reason === 'prompt' ? undefined : 'archive',
    )
  }
})

test('only a confirmed push to the reviewed destination can complete a queued archive', async () => {
  for (const result of ['pushed', 'upToDate', 'rejected', 'lost', 'changed', 'wrongBase']) {
    const { client, slot } = fixture()
    let calls = 0
    client.request = (async ({ operation }: any) => {
      if (operation.type === 'basePushState')
        return { type: 'workspace', result: { type: 'basePushState', state: { upstream } } }
      expect(operation).toEqual({ type: 'pushBase', cwd: owner.cwd, base })
      expect(slot.offer?.phase).toBe('pushing')
      acceptArchive(client, { ...slot.offer! }, () => {
        calls++
        return true
      })
      if (result === 'lost') throw new Error('lost acknowledgement')
      const outcome =
        result === 'changed'
          ? { pushed: { base, upstream: 'other' } }
          : result === 'wrongBase'
            ? { pushed: { base: 'other', upstream } }
            : { [result]: { base, upstream, message: 'rejected' } }
      return { type: 'workspace', result: { type: 'pushBase', outcome } }
    }) as WakuClient['request']
    const success = result === 'pushed' || result === 'upToDate'
    const request = pushLandedBase(client, owner.cwd, base, upstream, () => true, checkout)
    if (success) await request
    else await expect(request).rejects.toThrow()
    await Promise.resolve()
    expect(calls).toBe(success ? 1 : 0)
    expect(slot.offer?.phase).toBe(success ? undefined : 'push')
  }
})

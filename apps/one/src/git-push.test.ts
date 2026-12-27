import { expect, test } from 'bun:test'
import type { GitPanelSnapshot, WakuClient } from '@waku/client'
import { pushReviewedBranch, samePushTarget } from './git-push'

test('push checks branch ownership and never stages edits or retries an uncertain push', async () => {
  const reviewed = {
    branch: 'topic',
    head: 'original',
    origin_url: 'fixture',
    can_push: true,
    staged: [{ path: 'a' }],
    unstaged: [{ path: 'b' }],
  } as GitPanelSnapshot
  let snapshot = reviewed
  const calls: string[] = []
  const client = {
    request: async ({ operation }: { operation: { type: string } }) => {
      calls.push(operation.type)
      if (operation.type === 'inspectGitPanel')
        return { type: 'workspace', result: { type: 'gitPanel', snapshot } }
      throw new Error('lost acknowledgement')
    },
  } as unknown as WakuClient
  const push = (active = true) => pushReviewedBranch(client, '/repo', null, { reviewed, historyHead: undefined }, () => active)
  for (const change of [{ branch: 'other' }, { origin_url: 'other' }, { can_push: false }]) {
    snapshot = { ...reviewed, ...change }
    await expect(push()).rejects.toThrow('push target')
  }
  for (const head of ['replacement', undefined]) {
    snapshot = { ...reviewed, head }
    await expect(push()).rejects.toThrow('commit')
  }
  snapshot = { ...reviewed, staged: [], unstaged: [] }
  await expect(push(false)).rejects.toThrow('push target')
  await expect(push()).rejects.toThrow('Check the remote')
  expect(calls.filter((type) => type !== 'inspectGitPanel')).toEqual(['push'])
})

test('commit and push requires the reviewed destination even when the file list is unchanged', () => {
  const upstream = { name: 'origin/topic', ahead: 1, behind: 0 }
  const reviewed = { branch: 'topic', origin_url: 'original', can_push: true, upstream }
  for (const changed of [
    { origin_url: 'replacement' },
    { branch: 'other' },
    { can_push: false },
    { upstream: null },
    { upstream: { ...upstream, name: 'other/topic' } },
  ])
    expect(samePushTarget(reviewed, { ...reviewed, ...changed })).toBe(false)
  expect(samePushTarget(reviewed, { ...reviewed, upstream: { ...upstream, ahead: 2 } })).toBe(true)
})

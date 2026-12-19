import { expect, test } from 'bun:test'
import type { GitPanelSnapshot, WakuClient } from '@waku/client'
import { pushReviewedBranch } from './git-push'

test('push checks branch ownership and never stages edits or retries an uncertain push', async () => {
  const reviewed = {
    branch: 'topic',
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
  const push = (active = true) => pushReviewedBranch(client, '/repo', null, reviewed, () => active)
  for (const change of [{ branch: 'other' }, { origin_url: 'other' }, { can_push: false }]) {
    snapshot = { ...reviewed, ...change }
    await expect(push()).rejects.toThrow('push target')
  }
  snapshot = reviewed
  await expect(push(false)).rejects.toThrow('push target')
  await expect(push()).rejects.toThrow('Check the remote')
  expect(calls.filter((type) => type !== 'inspectGitPanel')).toEqual(['push'])
})

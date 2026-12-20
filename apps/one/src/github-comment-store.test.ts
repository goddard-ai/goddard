import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import type { InboxDetail } from './github-inbox-detail-data'
import { createGithubCommentStore } from './github-comment-store'

const item = {
  kind: 'issue',
  cwd: '/repo',
  projectId: 'project',
  detail: { summary: { number: 7 } },
} as InboxDetail
const repo = {
  type: 'workspace',
  result: { type: 'gitHubRepo', repo: { owner: 'Owner', name: 'Repo' } },
}
const ack = { type: 'workspace', result: { type: 'ack' } }

test('posting checks the repository, blocks duplicate dispatch and preserves newer typing', async () => {
  const calls: any[] = []
  let finish!: (response: unknown) => void
  const client = {
    request: async ({ operation }: any) => {
      calls.push(operation)
      if (operation.type === 'resolveGitHubRepo') return repo
      return await new Promise((resolve) => {
        finish = resolve
      })
    },
  } as unknown as WakuClient
  const store = createGithubCommentStore()
  store.edit('  first comment  ')
  const pending = store.post(client, item, 'owner/repo', () => true)
  await Promise.resolve()
  expect(await store.post(client, item, 'owner/repo', () => true)).toBe(false)
  store.edit('newer draft')
  finish(ack)
  expect(await pending).toBe(true)
  expect(store.getSnapshot()).toEqual({ draft: 'newer draft', posting: false, error: null })
  expect(calls).toEqual([
    { type: 'resolveGitHubRepo', cwd: '/repo' },
    { type: 'postWorkItemComment', cwd: '/repo', kind: 'issue', number: 7, body: 'first comment' },
  ])
})

test('changed repositories or cancelled visits cannot post and keep the draft', async () => {
  const calls: string[] = []
  let current = true
  const client = {
    request: async ({ operation }: any) => {
      calls.push(operation.type)
      current = false
      return repo
    },
  } as unknown as WakuClient
  const store = createGithubCommentStore()
  store.edit('draft')
  expect(await store.post(client, item, 'owner/repo', () => current)).toBe(false)
  expect(calls).toEqual(['resolveGitHubRepo'])
  expect(store.getSnapshot().draft).toBe('draft')
  current = true
  expect(await store.post(client, item, 'different/repo', () => true)).toBe(false)
  expect(calls).toEqual(['resolveGitHubRepo', 'resolveGitHubRepo'])
})

test('an unconfirmed post retains the draft and warns before retry', async () => {
  const client = {
    request: async ({ operation }: any) => {
      if (operation.type === 'resolveGitHubRepo') return repo
      throw new Error('connection lost')
    },
  } as unknown as WakuClient
  const store = createGithubCommentStore()
  store.edit('draft')
  expect(await store.post(client, item, 'owner/repo', () => true)).toBe(false)
  expect(store.getSnapshot()).toEqual({
    draft: 'draft',
    posting: false,
    error: 'Could not confirm the comment was posted. Check GitHub before retrying.',
  })
})

test('a confirmed pull request comment clears the submitted draft', async () => {
  const calls: any[] = []
  const client = {
    request: async ({ operation }: any) => {
      calls.push(operation)
      return operation.type === 'resolveGitHubRepo' ? repo : ack
    },
  } as unknown as WakuClient
  const pull = { ...item, kind: 'pullRequest' } as InboxDetail
  const store = createGithubCommentStore()
  store.edit('  fixed  ')
  expect(await store.post(client, pull, 'Owner/Repo', () => true)).toBe(true)
  expect(store.getSnapshot().draft).toBe('')
  expect(calls.at(-1)).toMatchObject({ kind: 'pullRequest', number: 7, body: 'fixed' })
})

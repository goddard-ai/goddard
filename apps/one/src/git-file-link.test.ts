import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { githubFileUrl, watchGithubFile } from './git-file-link'

const target = { path: 'src/a b#%.ts', source: 'worktree' } as const
const metadata = {
  origin_url: 'git@github.com:example/tools.git',
  repository: '/checkout',
  current: 'local',
  detached_head: null,
}
const base = 'https://github.com/example/tools/blob/'

function fixture(remote: () => unknown, snapshot: unknown = metadata) {
  const operations: unknown[] = []
  let notify: ((status: string) => void) | null = null
  const client = {
    connected: true,
    subscribeConnectionState(listener: (status: string) => void) {
      notify = listener
      listener('connected')
      return () => {
        notify = null
      }
    },
    async request({ operation }: { operation: { type: string } }) {
      operations.push(operation)
      if (operation.type === 'inspectBranchMetadata')
        return { type: 'workspace', result: { type: 'branchMetadata', snapshot } }
      return { type: 'workspace', result: { type: 'remoteFile', file: await remote() } }
    },
  } as unknown as WakuClient
  return { client, operations, change: (status: string) => notify?.(status) }
}

test('GitHub uses the verified tracking ref and repository path for nested workspaces', async () => {
  const { client, operations } = fixture(() => ({
    reference: 'feature/issue#1',
    path: 'nested/src/a b#%?.ts',
  }))
  const cwd = '/checkout/nested'
  const expected = base + 'feature/issue%231/nested/src/a%20b%23%25%3F.ts'
  expect(await githubFileUrl(client, cwd, { ...target, root: cwd })).toBe(expected)
  expect(operations).toEqual([
    { type: 'inspectBranchMetadata', cwd, identity_only: false },
    { type: 'resolveRemoteFile', cwd, path: target.path },
  ])
  expect(await githubFileUrl(client, cwd, target)).toBe(expected)
  expect(operations.at(-1)).toEqual({
    type: 'resolveRemoteFile',
    cwd: '/checkout',
    path: target.path,
  })
})

test('verified absence hides the link, while unsupported lookups fall back to branch or detached head', async () => {
  const unavailable = () => {
    throw new Error('unsupported')
  }
  expect(await githubFileUrl(fixture(() => null).client, '/checkout', target)).toBeNull()
  expect(await githubFileUrl(fixture(unavailable).client, '/checkout', target)).toBe(
    base + 'local/src/a%20b%23%25.ts',
  )
  const detached = fixture(unavailable, { ...metadata, current: null, detached_head: '123abcd' })
  expect(await githubFileUrl(detached.client, '/checkout', target)).toBe(
    base + '123abcd/src/a%20b%23%25.ts',
  )
})

test('no links or tracking lookups for unrelated origins, ref previews or mismatched roots', async () => {
  const { client, operations } = fixture(() => null, {
    ...metadata,
    origin_url: 'https://github.com.example/team/repo',
  })
  for (const source of ['base', 'head'] as const)
    expect(await githubFileUrl(client, '/checkout', { ...target, source })).toBeNull()
  expect(await githubFileUrl(client, '/checkout', { ...target, root: '/other' })).toBeNull()
  expect(await githubFileUrl(client, '/checkout', { ...target, path: '../outside' })).toBeNull()
  expect(operations).toHaveLength(0)
  expect(await githubFileUrl(client, '/checkout', target)).toBeNull()
  expect(operations).toHaveLength(1)
})

test('disconnect clears the action and late replies never replace a fresh link', async () => {
  const stale = Promise.withResolvers<unknown>()
  const started = Promise.withResolvers<void>()
  const ready = Promise.withResolvers<void>()
  let first = true
  const { client, change } = fixture(() => {
    if (!first) return { reference: 'main', path: 'now.ts' }
    first = false
    started.resolve()
    return stale.promise
  })
  const links: (string | null)[] = []
  const stop = watchGithubFile(client, '/checkout', target, (url) => {
    links.push(url)
    if (url) ready.resolve()
  })
  await started.promise
  expect(links).toEqual([null])
  change('disconnected')
  change('connected')
  await ready.promise
  stale.reject(new Error('old connection'))
  await Bun.sleep(0)
  expect(links.filter(Boolean)).toEqual([base + 'main/now.ts'])
  change('disconnected')
  expect(links.at(-1)).toBeNull()
  stop?.()
  change('connected')
  expect(links).toHaveLength(5)
})

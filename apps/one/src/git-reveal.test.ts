import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { gitRevealPath, reviewMenuEntry, gitCheckoutRoot } from './git-reveal'

test('resolves a status path at the checkout root for nested workspaces', async () => {
  const requests: unknown[] = []
  const client = {
    request: async (request: unknown) => {
      requests.push(request)
      return {
        type: 'workspace',
        result: { type: 'branchMetadata', snapshot: { repository: '/repo' } },
      }
    },
  } as unknown as WakuClient
  expect(await gitRevealPath(client, '/repo/subdir', 'src/a b.ts')).toBe('/repo/src/a b.ts')
  expect(requests).toEqual([
    {
      type: 'workspace',
      operation: { type: 'inspectBranchMetadata', cwd: '/repo/subdir', identity_only: true },
    },
  ])
})

test('does not resolve paths outside the checkout or invalid daemon replies', async () => {
  let requests = 0
  const client = {
    request: async () => {
      requests++
      return { type: 'workspace', result: { type: 'ack' } }
    },
  } as unknown as WakuClient
  for (const path of ['/etc/passwd', '../outside', 'src/../outside', 'bad\0name'])
    await expect(gitRevealPath(client, '/repo', path)).rejects.toThrow()
  expect(requests).toBe(0)
  await expect(gitRevealPath(client, '/repo', 'src/file')).rejects.toThrow(
    'Could not find the Git checkout.',
  )
})

test('review menu uses the checkout root, retaining the relative read path and file name', async () => {
  const client = {
    request: async () => ({
      type: 'workspace',
      result: { type: 'branchMetadata', snapshot: { repository: '/repo/' } },
    }),
  } as unknown as WakuClient
  const root = await gitCheckoutRoot(client, '/repo/nested')
  expect(reviewMenuEntry(root, 'src/a b.ts')).toEqual({
    absolutePath: '/repo/src/a b.ts',
    relativePath: 'src/a b.ts',
    name: 'a b.ts',
    isDir: false,
  })
  expect(reviewMenuEntry('/', 'app.ts')?.absolutePath).toBe('/app.ts')
})
test('remote, unresolved and unsafe paths do not produce local menu targets', () => {
  expect(reviewMenuEntry(null, 'a')).toBeNull()
  for (const path of [null, '', '/absolute', 'a//b', 'a/../b', './a', 'a\0b'])
    expect(reviewMenuEntry('/checkout', path)).toBeNull()
})

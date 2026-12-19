import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { readSidebarProjectBranch } from './sidebar-project-branch'

test('project labels use the owning daemon branch or detached revision', async () => {
  let snapshot: { current: string | null; detached_head: string | null } | null = {
    current: 'feature',
    detached_head: null,
  }
  const calls: unknown[] = []
  const client = {
    async request(command: unknown) {
      calls.push(command)
      return { type: 'workspace', result: { type: 'branchMetadata', snapshot } }
    },
  } as unknown as WakuClient
  expect(await readSidebarProjectBranch(client, '/remote/repo')).toBe('feature')
  expect(calls[0]).toEqual({
    type: 'workspace',
    operation: { type: 'inspectBranchMetadata', cwd: '/remote/repo', identity_only: true },
  })
  snapshot = { current: null, detached_head: 'abc123' }
  expect(await readSidebarProjectBranch(client, '/remote/repo')).toBe('abc123')
  snapshot = null
  expect(await readSidebarProjectBranch(client, '/remote/repo')).toBeNull()
})

test('unexpected branch responses cannot be mistaken for a label', async () => {
  const client = {
    async request() {
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  await expect(readSidebarProjectBranch(client, '/repo')).rejects.toThrow(
    'Could not load project branch',
  )
})

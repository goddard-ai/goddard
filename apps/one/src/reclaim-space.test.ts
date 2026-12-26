import { expect, test } from 'bun:test'
import type { AgentSession, WakuClient } from '@waku/client'
import { inspectReclaimSpace, reclaimSpace } from './reclaim-space'

test('reclaim scans shared checkouts once and rechecks a side chat before deleting', async () => {
  const task = {
    id: 'parent', title: 'Parent', status: 'idle', detail_loaded: false, updated_at: 1,
    workspace: { kind: 'worktree', path: '/checkout', name: 'checkout' },
  } as AgentSession
  let child = { ...task, id: 'child', side_chat_of: 'parent' }
  const calls: string[] = []
  const client = {
    async request(command: { type: string; operation?: { type: string } }) {
      calls.push(command.operation?.type ?? command.type)
      if (command.type === 'loadTaskState') return { type: 'taskState', sessions: [task, child] }
      if (command.operation?.type === 'inspectReclaimable')
        return { type: 'workspace', result: { type: 'reclaimable', entries: [{ path: '/checkout/target', bytes: 10 }] } }
      if (command.operation?.type === 'inspectTaskScratch')
        return { type: 'workspace', result: { type: 'taskScratch', path: '/scratch', bytes: 20 } }
      throw new Error('Unexpected deletion.')
    },
  } as unknown as WakuClient
  const rows = await inspectReclaimSpace(client, [task, child], null, () => true)
  expect(rows.map((row) => row.taskId)).toEqual(['parent'])
  expect(calls).toEqual(['inspectReclaimable', 'inspectTaskScratch'])
  child = { ...child, status: 'working' }
  const result = await reclaimSpace(client, rows, () => null, () => true)
  expect(result.bytes).toBe(0)
  expect(result.failures).toEqual(['Parent: The checkout or scratch pool is in use or has changed.'])
  expect(calls).not.toContain('reclaimPaths')
  expect(calls).not.toContain('reclaimTaskScratch')
})

test('a replaced daemon receives no requests from its old reclaim rows', async () => {
  const client = {
    async request() { throw new Error('Unexpected request to the retired daemon.') },
  } as unknown as WakuClient
  const result = await reclaimSpace(client, [{
    taskId: 'same', title: 'Remote task', cwd: '/remote', paths: [{ path: '/remote/target', bytes: 10 }],
    scratch: null,
  }], () => null, () => false)
  expect(result).toEqual({ bytes: 0, failures: ['Remote task: The daemon connection changed.'] })
})

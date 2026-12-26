import { expect, test } from 'bun:test'
import type { AgentSession, WakuClient } from '@waku/client'
import { moveTaskToWorktree } from './move-task-worktree'

test('a task that starts during a checkout copy is not rebound', async () => {
  const task = {
    id: 'task', project_id: 'project', status: 'idle',
    workspace: { kind: 'local' }, metadata_revision: 1,
  } as AgentSession
  const requests: string[] = []
  const client = {
    connected: true,
    async request(command: { type: string }) {
      requests.push(command.type)
      if (command.type === 'loadTaskState') return {
        type: 'taskState',
        projects: [{ id: 'project', path: '/repo' }],
        sessions: [requests.length === 1 ? task : { ...task, status: 'working' }],
      }
      if (command.type === 'workspace') return {
        type: 'workspace',
        result: { type: 'worktreeCreated', worktree: { path: '/copy', name: 'copy' } },
      }
      throw new Error(`Unexpected RPC: ${command.type}`)
    },
  } as unknown as WakuClient
  await expect(moveTaskToWorktree(client, task, '/repo', () => true))
    .rejects.toThrow('The worktree copy is at /copy.')
  expect(requests).toEqual(['loadTaskState', 'workspace', 'loadTaskState'])
})

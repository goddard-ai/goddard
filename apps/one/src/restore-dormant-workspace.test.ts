import { expect, test } from 'bun:test'
import type { AgentSession, WakuClient } from '@waku/client'
import { restoreDormantWorkspace } from './restore-dormant-workspace'
import { retireWorkspace } from './workspace-use'

test('restore holds the workspace until the daemon confirms its placement', async () => {
  const task = {
    id: 'restore-held-task',
    project_id: 'p',
    metadata_revision: 1,
    archived_at: null,
    dormant_at: 50,
    updated_at: 50,
    pinned_at: null,
    workspace: { kind: 'local' },
  } as AgentSession
  let release!: () => void
  let started!: () => void
  const entered = new Promise<void>((resolve) => {
    started = resolve
  })
  const pending = new Promise<void>((resolve) => {
    release = resolve
  })
  const client = {
    connected: true,
    request: async (command: { type: string }) => {
      if (command.type === 'loadTaskState')
        return {
          type: 'taskState',
          sessions: [task],
          projects: [{ id: 'p', path: '/repo' }],
          projectlessRoot: '/chats',
        }
      if (command.type === 'applySidebarIntent') {
        started()
        await pending
        return {
          type: 'sidebarIntent',
          result: { type: 'task', session: { ...task, dormant_at: null } },
        }
      }
      throw new Error(command.type)
    },
  } as unknown as WakuClient
  const restore = restoreDormantWorkspace(
    { client, clientId: 'client', generation: () => 1, current: () => true },
    task,
    null,
  )
  await entered
  let removed = false
  expect(
    await retireWorkspace([task.id], async () => {
      removed = true
    }),
  ).toBe(false)
  expect(removed).toBe(false)
  release()
  await restore
  expect(
    await retireWorkspace([task.id], async () => {
      removed = true
    }),
  ).toBe(true)
})

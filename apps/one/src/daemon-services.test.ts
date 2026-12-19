import { expect, test } from 'bun:test'
import type { AgentSession, WakuClient } from '@waku/client'
import { createDaemonServiceRegistry, createDaemonServices } from './daemon-services'
import { newTask } from './new-task'
import { createFollowUpStore } from './follow-up-store'

test('daemon services keep drafts and task state isolated even when IDs overlap', async () => {
  const client = {
    request: async () => ({
      type: 'settings',
      settings: { composer_drafts_experiment_enabled: false },
    }),
  } as unknown as WakuClient
  const options = {
    changed() {},
    isSelected: () => false,
    beforeDispatch: async () => {},
    checkMutation() {},
    checkpointError() {},
  }
  const registry = createDaemonServiceRegistry(options)
  const local = registry.forDaemon('local')
  const remote = registry.forDaemon('remote:host')
  expect(registry.forDaemon('local')).toBe(local)
  expect(registry.forDaemon('remote:host')).toBe(remote)
  local.bindClient(client)
  remote.bindClient(client)
  await Promise.all([local.drafts.load(), remote.drafts.load()])
  const task = { id: 'same-id' } as AgentSession
  local.drafts.edit(task, 'local draft')
  remote.drafts.edit(task, 'remote draft')
  expect(local.drafts.drafts[task.id]?.draft.text).toBe('local draft')
  expect(remote.drafts.drafts[task.id]?.draft.text).toBe('remote draft')
  expect(local.transcript).not.toBe(remote.transcript)
  expect(local.live).not.toBe(remote.live)
  expect(local.followUps).not.toBe(remote.followUps)
  expect(local.checkpoints).not.toBe(remote.checkpoints)
})

test('a stale disconnect cannot detach a newer client for the same daemon', async () => {
  const requests: string[] = []
  const client = (name: string) =>
    ({
      request: async () => {
        requests.push(name)
        return {
          type: 'settings',
          settings: { composer_drafts_experiment_enabled: false },
        }
      },
    }) as unknown as WakuClient
  const services = createDaemonServices('remote:host', {
    changed() {},
    isSelected: () => false,
    beforeDispatch: async () => {},
    checkMutation() {},
    checkpointError() {},
  })
  const old = services.bindClient(client('old'))
  const current = services.bindClient(client('new'))
  old()
  await services.drafts.load()
  expect(requests).toEqual(['new'])
  current()
  await services.drafts.load()
  expect(requests).toEqual(['new'])
})

test('a retired remote binding rejects mutations before asynchronous cleanup runs', async () => {
  let valid = true
  let requests = 0
  const client = {
    connected: true,
    request: async () => {
      requests++
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const services = createDaemonServices('remote:host', {
    changed() {},
    isSelected: () => false,
    beforeDispatch: async () => {},
    checkMutation() {},
    checkpointError() {},
  })
  services.bindClient(client, () => valid)
  valid = false
  await expect(services.followUps.remove('task', 'queued')).rejects.toThrow('connection changed')
  expect(requests).toBe(0)
})

test('a queued prompt prepared on an old connection cannot use the replacement connection', async () => {
  const task = {
    ...newTask('project'),
    turns: [{ id: 'turn', status: 'completed', turn_count: 1 }],
    queued_messages: [{ id: 'queued', content: 'follow up', durable: true }],
  } as AgentSession
  let release!: (response: unknown) => void
  let started!: () => void
  const captureStarted = new Promise<void>((resolve) => {
    started = resolve
  })
  const oldRequests: string[] = []
  const newRequests: string[] = []
  const dispatchOwners: string[] = []
  const oldClient = {
    connected: true,
    request: async (command: { type: string }) => {
      oldRequests.push(command.type)
      if (command.type === 'hydrateSession') return { type: 'session', session: task }
      if (command.type === 'loadTaskState')
        return {
          type: 'taskState',
          projects: [{ id: 'project', path: '/repo' }],
        }
      if (command.type === 'attachSession') return { type: 'sessionRuntime', runtimeId: 'runtime' }
      if (command.type === 'workspace') {
        started()
        return await new Promise((resolve) => {
          release = resolve
        })
      }
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const newClient = {
    connected: true,
    request: async (command: { type: string }) => {
      newRequests.push(command.type)
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const services = createDaemonServices('remote:host', {
    changed() {},
    isSelected: () => true,
    beforeDispatch: async (identity) => {
      dispatchOwners.push(identity)
    },
    checkMutation() {},
    checkpointError() {},
  })
  services.bindClient(oldClient)
  const pending = services.followUps.refresh(task.id)
  await captureStarted
  services.bindClient(newClient)
  release({ type: 'ack' })
  await pending
  expect(oldRequests).not.toContain('promptWithConfiguration')
  expect(newRequests).toEqual([])
  expect(dispatchOwners).toEqual(['remote:host'])
  expect(services.live.taskId).toBeNull()
})

test('a replacement between observation and prompt dispatch fences the old client', async () => {
  const task = {
    ...newTask('project'),
    turns: [{ id: 'turn', status: 'completed', turn_count: 1 }],
    queued_messages: [{ id: 'queued', content: 'follow up', durable: true }],
  } as AgentSession
  const requests: string[] = []
  const old = {
    connected: true,
    request: async (command: { type: string }) => {
      requests.push(command.type)
      if (command.type === 'hydrateSession') return { type: 'session', session: task }
      if (command.type === 'loadTaskState')
        return {
          type: 'taskState',
          projects: [{ id: 'project', path: '/repo' }],
        }
      if (command.type === 'attachSession') return { type: 'sessionRuntime', runtimeId: 'runtime' }
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const replacement = { connected: true } as unknown as WakuClient
  const store = createFollowUpStore(
    () => {},
    async (_task, origin) => {
      expect(origin).toBe(old)
      queueMicrotask(() => store.setClient(replacement))
    },
    async () => {},
  )
  store.setClient(old)
  await store.refresh(task.id)
  expect(requests).not.toContain('promptWithConfiguration')
})

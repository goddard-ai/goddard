import { expect, test } from 'bun:test'
import type { AgentSession, SequencedEvent, WakuClient } from '@waku/client'
import { computerAppGrant } from './computer-approval'
import { createLiveRuntimeStore } from './live-runtime-store'
import { newTask } from './new-task'

const grant = { bundleId: 'com.example.Editor', appName: 'Éditeur', verified: true }
function approval(scope = 'app:' + grant.bundleId) {
  const id = { nonce: 'abcd', scope, app_name: grant.appName, bundle_id: grant.bundleId }
  return {
    requestId: 'goddard-computer-use:' + Buffer.from(JSON.stringify(id)).toString('base64url'),
    title: 'Allow control?',
    titleI18n: { key: 'computer_use.allow_control', args: { app: grant.appName } },
    detail: 'Control the editor',
    options: [
      { id: 'task', label: 'Allow for task', allow: true },
      { id: 'always', label: 'Always allow app', allow: true },
      { id: 'deny', label: 'Deny', allow: false },
    ],
  }
}

test('only bundle-scoped REPL requests can identify a persistent grant', () => {
  expect(computerAppGrant(approval())).toEqual(grant)
  for (const scope of ['app:other', 'desktop', 'browser', 'browser:existing-profile', 'clipboard'])
    expect(computerAppGrant(approval(scope))).toBeNull()
  for (const requestId of ['provider', 'goddard-computer-use:!!', 'goddard-computer-use:e30'])
    expect(computerAppGrant({ ...approval(), requestId })).toBeNull()
  expect(computerAppGrant({ ...approval(), titleI18n: undefined })).toBeNull()
  expect(computerAppGrant({ ...approval(), options: [] })).toBeNull()
})

async function setup() {
  const task = {
    ...newTask('project'),
    id: 'task',
    status: 'waiting',
    turns: [{ id: 'turn', status: 'running', turn_count: 1 }],
  } as AgentSession
  const settings = {
    computer_use_enabled: true,
    computer_use_experiment_enabled: true,
    computer_use_allowed_apps: [grant],
    untouched: 'preserve',
  }
  let listen!: (event: SequencedEvent) => void
  const writes: any[] = []
  const replies: unknown[] = []
  const client = {
    connected: true,
    runtimeEventsEnabled: true,
    taskViewsAvailable: false,
    transcriptWindowsAvailable: true,
    subscribe(_task: string, _runtime: string, next: typeof listen) {
      listen = next
      return () => {}
    },
    async request(command: any, taskId?: string, runtimeId?: string) {
      switch (command.type) {
        case 'attachSession':
          return { type: 'sessionRuntime', runtimeId: 'runtime' }
        case 'readTranscriptWindow':
          return {
            type: 'transcriptWindow',
            window: {
              sessionId: task.id,
              entries: [],
              turns: task.turns,
              queuedMessages: [],
              sessionHeader: task,
              eventCursor: { runtime_id: 'runtime', epoch: 'epoch', sequence: 0 },
            },
          }
        case 'getSettings':
          return { type: 'settings', settings: structuredClone(settings) }
        case 'updateSettings':
          writes.push(command.settings)
          return { type: 'ack' }
        case 'respond':
          replies.push([command.optionId, command.requestId, taskId, runtimeId])
          return { type: 'ack' }
        default:
          throw new Error(command.type)
      }
    },
  } as unknown as WakuClient
  const live = createLiveRuntimeStore(() => {})
  await live.open(client, task)
  await Bun.sleep(0)
  let sequence = 0
  function emit(event: SequencedEvent['event']) {
    listen({
      sessionId: task.id,
      runtimeId: 'runtime',
      epoch: 'epoch',
      sequence: ++sequence,
      event,
    })
  }
  return { settings, live, writes, replies, emit }
}

test('verified grants answer only the current task and never reauthorize after settlement', async () => {
  const { live, writes, replies, emit } = await setup()
  try {
    const payload = approval()
    emit({ kind: 'permission', payload })
    await Bun.sleep(0)
    expect(replies).toEqual([['task', payload.requestId, 'task', 'runtime']])
    expect(live.permission).toBeNull()
    emit({ kind: 'permission', payload })
    emit({ kind: 'requestSettled', payload: { requestId: payload.requestId } })
    await Bun.sleep(0)
    expect(live.permission).toBeNull()
    emit({ kind: 'permission', payload })
    live.clear()
    await Bun.sleep(0)
    expect(replies).toHaveLength(1)
    expect(writes).toEqual([])
  } finally {
    live.clear()
  }
})

test('Always replaces an unverified app grant on the owning daemon after acknowledgement', async () => {
  const { settings, live, writes, replies, emit } = await setup()
  try {
    const payload = approval()
    const other = { ...grant, bundleId: 'com.example.Other' }
    settings.computer_use_allowed_apps = [{ ...grant, verified: false }, other]
    emit({ kind: 'permission', payload })
    await Bun.sleep(0)
    expect(replies).toEqual([])
    expect(live.permission?.requestId).toBe(payload.requestId)
    settings.untouched = 'new value'
    await live.respondPermission(payload.requestId, 'always')
    expect(replies).toEqual([['always', payload.requestId, 'task', 'runtime']])
    expect(writes).toEqual([{ ...settings, computer_use_allowed_apps: [other, grant] }])
    expect(live.permission).toBeNull()
  } finally {
    live.clear()
  }
})

test('an experiment opt-out keeps an existing grant from answering the request', async () => {
  const { settings, live, writes, replies, emit } = await setup()
  try {
    settings.computer_use_experiment_enabled = false
    const payload = approval()
    emit({ kind: 'permission', payload })
    await Bun.sleep(0)
    expect(live.permission?.requestId).toBe(payload.requestId)
    await live.respondPermission(payload.requestId, 'deny')
    expect(replies).toEqual([['deny', payload.requestId, 'task', 'runtime']])
    expect(writes).toEqual([])
  } finally {
    live.clear()
  }
})

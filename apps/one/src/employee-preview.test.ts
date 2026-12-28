import { acceptLiveSteer } from './live-steer'
import { expect, test } from 'bun:test'
import type { AgentSession, WakuClient } from '@waku/client'
import { createEmployeePreviews } from './employee-preview'
import { createComposerDraftStore } from './composer-draft-store'
import { newTask, prepareNewTask } from './new-task'

function fixture() {
  const session: AgentSession = { ...newTask('project'), id: 'worker' }
  const message = { id: 'prompt', content: 'review', created_at: 10 }
  let expire: (() => void) | undefined
  let hydrated = 0
  let recovered = 0
  const tracker = createEmployeePreviews((fn) => {
    expire = fn
    return () => {
      expire = undefined
    }
  })
  const client = {
    connected: true,
    async request(command: { type: string }) {
      if (command.type === 'getSettings')
        return { type: 'settings', settings: { composer_drafts_experiment_enabled: false } }
      hydrated++
      return { type: 'session', session }
    },
  } as unknown as WakuClient
  const handle = tracker.start(client, session.id, message, () => {
    recovered++
  })
  return {
    session,
    client,
    message,
    tracker,
    handle,
    expire: () => expire?.(),
    counts: () => [hydrated, recovered],
  }
}

test('employee preview appears during admission and a queue event before the receipt prevents recovery', async () => {
  const f = fixture()
  expect(f.tracker.state.worker).toEqual([f.message])
  f.tracker.observe({ ...f.session, id: 'other', queued_messages: [f.message] })
  expect(f.tracker.state.worker).toHaveLength(1)
  f.tracker.observe({ ...f.session, queued_messages: [f.message] })
  f.handle.accepted()
  await f.expire()
  expect(f.counts()).toEqual([0, 0])
  expect(f.tracker.state.worker).toBeUndefined()
})

test('a late delivery during timeout reconciliation supersedes an empty snapshot', async () => {
  const f = fixture()
  f.handle.accepted()
  const check = f.expire()
  f.tracker.observe({ ...f.session, queued_messages: [f.message] })
  await check
  expect(f.counts()).toEqual([1, 0])
})

test('timeout checks delivery after navigation and recovers only missing receipts once', async () => {
  for (const delivered of [true, false]) {
    const f = fixture()
    f.handle.accepted()
    if (delivered) f.session.queued_messages = [f.message]
    await f.expire()
    await f.expire()
    expect(f.counts()).toEqual([1, delivered ? 0 : 1])
    expect(f.tracker.state.worker).toBeUndefined()
  }
})

test('recovery restores the cleared slot and never replaces newer edits or crosses clients', async () => {
  const { client, session } = fixture()
  const store = createComposerDraftStore(client)
  await store.load()
  store.edit(session, 'original')
  store.clearSubmitted(session, store.drafts.worker!.version)
  expect(store.recoverEmployee(fixture().client, session, { text: 'other' })).toBe(false)
  expect(store.recoverEmployee(client, session, { text: 'original' })).toBe(true)
  expect(store.drafts.worker!.draft.text).toBe('original')
  store.edit(session, 'newer')
  expect(store.recoverEmployee(client, session, { text: 'original' })).toBe(false)
  expect(store.drafts.worker!.draft.text).toBe('newer')
})

test('accepted employee steers retain the visible text and attachments on the running turn', () => {
  const { session, client, tracker } = fixture()
  const { task, turnId } = prepareNewTask(session, 'Go')
  task.status = 'working'
  const message = {
    id: 'steer',
    content: 'read @a',
    display_content: 'read',
    attachments: [{ name: 'a', mention: 'a', path: '/test/a', is_dir: false, is_image: false }],
    created_at: 20,
  }
  tracker.start(client, task.id, message, () => {})
  expect(tracker.lookup('another', message.id)).toBeUndefined()
  acceptLiveSteer(task, { submissionId: message.id, message: message.content }, tracker.lookup)
  tracker.observe(task)
  expect(task.messages.at(-1)).toMatchObject({ ...message, turn_id: turnId })
  expect(tracker.lookup(task.id, message.id)).toBeUndefined()
})

test('rejection racing admission waits for success and cannot requeue a failed send', () => {
  for (const success of [true, false]) {
    const { tracker, client, session } = fixture()
    let rejected = 0
    const handle = tracker.start(
      client,
      session.id,
      { id: 'race', content: 'message', created_at: 8 },
      () => {},
      () => {
        rejected++
      },
    )
    tracker.reject(session.id, { submissionId: 'race' })
    expect(rejected).toBe(0)
    if (success) handle.accepted()
    else handle.cancel()
    tracker.reject(session.id, { submissionId: 'race' })
    expect(rejected).toBe(success ? 1 : 0)
    expect(tracker.lookup(session.id, 'race')).toBeUndefined()
  }
})

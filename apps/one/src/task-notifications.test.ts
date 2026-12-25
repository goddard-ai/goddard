import { expect, test } from 'bun:test'
import type { SequencedEvent, WakuClient } from '@waku/client'
import { createTaskNotificationObserver } from './task-notification-observer'

function fixture(hasCatalog = true) {
  const permissionRequested = Promise.withResolvers<void>()
  const permission = Promise.withResolvers<{ granted: boolean }>()
  const scheduled: string[] = []
  const observer = createTaskNotificationObserver({
    notifications: {
      getPermissions: async () => ({
        granted: false, status: 'undetermined', canAskAgain: true,
      }),
      requestPermissions: () => {
        permissionRequested.resolve()
        return permission.promise
      },
      schedule: async (request: { content: { body: string } }) => {
        scheduled.push(request.content.body)
        return 'scheduled'
      },
    } as Parameters<typeof createTaskNotificationObserver>[0]['notifications'],
    isActive: async () => false,
    playSound: async () => {},
  }, () => ({
    notifyTurnFinished: true, notifyWaitingInput: true, completionSoundEnabled: false,
    completionSound: 'crystal', completionSoundVolume: 1, starredCompletionSound: false,
  }), 'local')
  const client = { taskViewsAvailable: true, connected: true } as WakuClient
  function publishCatalog() {
    observer.observe([{ id: 'task', project_id: 'project', title: 'Task', status: 'waiting' }],
      [], 'task', client, null)
  }
  if (hasCatalog) publishCatalog()
  function observe(kind: string, requestId: string, sequence: number) {
    observer.observeControl({
      type: 'event', sessionId: 'task', runtimeId: 'runtime', epoch: 'epoch', sequence,
      event: { kind, payload: { requestId, questions: [{ question: 'Continue?' }] } },
    } as SequencedEvent, client)
  }
  return { observer, observe, publishCatalog, scheduled, permission, permissionRequested }
}

test('a request settled during notification permission does not schedule a banner', async () => {
  const state = fixture()
  state.observe('permission', 'approval', 1)
  await state.permissionRequested.promise
  state.observe('requestSettled', 'approval', 2)
  state.permission.resolve({ granted: true })
  await Bun.sleep(0)
  expect(state.scheduled).toEqual([])
})

test('only the latest request in a waiting task may schedule its banner', async () => {
  const state = fixture()
  state.observe('permission', 'approval', 1)
  await state.permissionRequested.promise
  state.observe('userInputRequested', 'question', 2)
  state.observe('permission', 'approval', 1)
  state.permission.resolve({ granted: true })
  await Bun.sleep(0)
  expect(state.scheduled).toEqual(['Waiting for an answer'])
})

test('reset fences pending notification delivery across disconnect', async () => {
  const state = fixture()
  state.observe('userInputRequested', 'question', 1)
  await state.permissionRequested.promise
  state.observer.reset()
  state.permission.resolve({ granted: true })
  await Bun.sleep(0)
  expect(state.scheduled).toEqual([])
})

test('a live request before its catalog row is delivered when the task becomes known', async () => {
  const state = fixture(false)
  state.observe('userInputRequested', 'question', 1)
  state.publishCatalog()
  await state.permissionRequested.promise
  state.publishCatalog()
  state.permission.resolve({ granted: true })
  await Bun.sleep(0)
  expect(state.scheduled).toEqual(['Waiting for an answer'])
})

test('a request settled before the task appears in the catalog stays quiet', async () => {
  const state = fixture(false)
  state.observe('userInputRequested', 'question', 1)
  state.observe('requestSettled', 'question', 2)
  state.publishCatalog()
  state.permission.resolve({ granted: true })
  await Bun.sleep(0)
  expect(state.scheduled).toEqual([])
})

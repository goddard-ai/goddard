import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { desktopPreferencesIdentity } from './daemon-config'
import { notificationId, notificationProfile } from './notification-profile'
import { createTaskNotificationObserver } from './task-notification-observer'
import { taskNotificationTarget } from './task-notification-target'

const local = { kind: 'unconfigured' } as const
const profile = (path: string) =>
  notificationProfile(local, desktopPreferencesIdentity(local, path))

test('delivered banners only navigate in the matching preview of a task', async () => {
  const task = { id: '3c42e609-1cc7-41d5-8172-530620df5c91', project_id: 'project', title: 'Test' }
  const delivered = Promise.withResolvers<{
    identifier: string
    content: { data: Record<string, unknown> }
  }>()
  const observer = createTaskNotificationObserver(
    {
      notifications: {
        getPermissions: async () => ({ granted: true }),
        schedule: async (request: Parameters<typeof delivered.resolve>[0]) => {
          delivered.resolve(request)
          return 'scheduled'
        },
      } as unknown as Parameters<typeof createTaskNotificationObserver>[0]['notifications'],
      isActive: async () => false,
      playSound: async () => {},
    },
    () => ({
      notifyTurnFinished: true,
      notifyWaitingInput: true,
      completionSoundEnabled: false,
      completionSound: 'retro',
      completionSoundVolume: 1,
      starredCompletionSound: false,
    }),
    profile('/private/first'),
  )
  const client = { connected: true, taskViewsAvailable: true } as WakuClient
  for (const status of ['working', 'idle'] as const)
    observer.observe([{ ...task, status }], [], null, client, null)
  const { identifier, content } = await delivered.promise
  expect(JSON.stringify([identifier, content.data])).not.toContain('/private/first')
  const first = await profile('/private/first')
  const second = await profile('/private/second')
  expect(taskNotificationTarget(identifier, content.data, first)).toEqual({
    taskId: task.id,
    identifier,
  })
  expect(taskNotificationTarget(identifier, content.data, second)).toBeNull()
  expect(taskNotificationTarget(identifier, content.data, 'local')).toBeNull()
  expect(
    taskNotificationTarget(identifier, { taskId: task.id, daemonIdentity: second }, second),
  ).toBeNull()
  expect(notificationId('task', task.id, second!)).not.toBe(identifier)
})

test('external profile separates credentials without publishing the endpoint', async () => {
  const address = 'host:34123'
  const external = (token: string) =>
    notificationProfile({ kind: 'external', address, token }, address)
  const first = await external('token-one')
  expect(first).toMatch(/^[a-f0-9]{64}$/)
  expect(first).not.toBe(await external('token-two'))
  expect(await notificationProfile(local, 'local')).toBe('local')
  expect(await notificationProfile({ kind: 'invalid', message: 'missing' }, 'local')).toBeNull()
})

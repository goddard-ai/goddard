import { expect, test } from 'bun:test'
import type { SequencedEvent, WakuClient } from '@waku/client'
import { createTaskNotificationObserver, type TaskNotificationSettings } from './task-notification-observer'

function fixture(hasCatalog = true) {
  const permissionRequested = Promise.withResolvers<void>()
  const permission = Promise.withResolvers<{ granted: boolean }>()
  const scheduled: string[] = []
  const titles: string[] = []
  const preferences: TaskNotificationSettings = {
    notifyTurnFinished: true,
    notifyWaitingInput: true,
    completionSoundEnabled: false,
    completionSound: 'crystal',
    completionSoundVolume: 1,
    starredCompletionSound: false,
  }
  const observer = createTaskNotificationObserver(
    {
      notifications: {
        getPermissions: async () => ({
          granted: false,
          status: 'undetermined',
          canAskAgain: true,
        }),
        requestPermissions: () => {
          permissionRequested.resolve()
          return permission.promise.then((result) => ({
            ...result,
            status: 'granted' as const,
            canAskAgain: false,
          }))
        },
        schedule: async (request: { content: { body: string; title: string } }) => {
          titles.push(request.content.title)
          scheduled.push(request.content.body)
          return 'scheduled'
        },
      } as Parameters<typeof createTaskNotificationObserver>[0]['notifications'],
      isActive: async () => false,
      playSound: async () => {},
    },
    () => preferences,
    'local',
  )
  const client = { taskViewsAvailable: true, connected: true } as WakuClient
  function publishCatalog(
    status: 'waiting' | 'idle' | 'failed' | 'working' = 'waiting',
    focus: string | null = null,
    title = 'Task',
    auto_title?: string,
  ) {
    observer.observe(
      [{ id: 'task', project_id: 'project', title, auto_title, status }],
      [],
      'task',
      client,
      focus,
    )
  }
  if (hasCatalog) publishCatalog()
  function observe(kind: string, requestId: string, sequence: number) {
    observer.observeControl(
      {
        type: 'event',
        sessionId: 'task',
        runtimeId: 'runtime',
        epoch: 'epoch',
        sequence,
        event: { kind, payload: { requestId, questions: [{ question: 'Continue?' }] } },
      } as SequencedEvent,
      client,
    )
  }
  return {
    observer,
    observe,
    publishCatalog,
    scheduled,
    titles,
    permission,
    permissionRequested,
    preferences,
  }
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
  expect(state.scheduled).toEqual(['Waiting for your answer'])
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
  expect(state.scheduled).toEqual(['Waiting for your answer'])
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

test('disabling input banners during the system prompt suppresses the pending notification', async () => {
  const state = fixture()
  state.observe('permission', 'approval', 1)
  await state.permissionRequested.promise
  state.preferences.notifyWaitingInput = false
  state.permission.resolve({ granted: true })
  await Bun.sleep(0)
  expect(state.scheduled).toEqual([])
})

test.each([false, true])(
  'live sound settings apply independently of finished banners (remote=%s)',
  async (remote) => {
    const plays: Array<[string, number]> = []
    const preferences = {
      notifyTurnFinished: false,
      notifyWaitingInput: false,
      completionSoundEnabled: false,
      completionSound: 'retro',
      completionSoundVolume: 1.2,
      starredCompletionSound: true,
    }
    const task = { id: 't', project_id: 'p', title: 'Test', status: 'idle' as const }
    const client = {
      connected: true,
      taskViewsAvailable: true,
      async request() {
        return { type: 'session', session: task }
      },
    } as unknown as WakuClient
    let checks = 0
    const observer = createTaskNotificationObserver(
      {
        notifications: {} as Parameters<typeof createTaskNotificationObserver>[0]['notifications'],
        isActive: async () => {
          checks++
          return false
        },
        playSound: async (name, level) => {
          plays.push([name, level])
        },
      },
      () => preferences,
      remote ? undefined : 'local',
      remote ? { hostId: 'remote', scope: async () => 'ssh' } : undefined,
    )
    function observe(status: 'working' | 'idle', starred = true) {
      observer.observe([{ ...task, status }], [{ id: 'p', starred }], null, client, null)
    }
    observe('working')
    preferences.completionSoundEnabled = true
    observe('idle')
    await Bun.sleep(0)
    expect(plays).toEqual([['crystal', 1.2]])
    observe('working')
    preferences.starredCompletionSound = false
    preferences.completionSoundVolume = 0.4
    observe('idle')
    await Bun.sleep(0)
    expect(plays.at(-1)).toEqual(['retro', 0.4])
    observe('working')
    observe('idle')
    preferences.completionSoundEnabled = false
    await Bun.sleep(0)
    expect(plays).toHaveLength(2)
    expect(checks).toBe(0)
  },
)


test('focus excludes completed and stopped tasks even if it changes during permission', async () => {
  const state = fixture()
  state.publishCatalog('idle', 'other')
  state.publishCatalog('idle', null)
  state.permission.resolve({ granted: true })
  await Bun.sleep(0)
  expect(state.scheduled).toEqual([])

  const pending = fixture()
  pending.publishCatalog('failed', 'project')
  await pending.permissionRequested.promise
  pending.publishCatalog('failed', 'other')
  pending.permission.resolve({ granted: true })
  await Bun.sleep(0)
  expect(pending.scheduled).toEqual([])
})

test('banners use the latest desktop locale, automatic title and localized fallback', async () => {
  const state = fixture()
  state.publishCatalog('idle', 'project', 'New task')
  await state.permissionRequested.promise
  state.preferences.locale = 'ja'
  state.publishCatalog('idle', 'project', 'New task', 'Automatic title')
  state.permission.resolve({ granted: true })
  await Bun.sleep(0)
  expect(state.scheduled).toEqual(['ターンが完了しました'])
  expect(state.titles).toEqual(['Automatic title'])

  state.preferences.locale = 'zh-CN'
  state.publishCatalog('working')
  state.publishCatalog('failed', null, 'New task')
  await Bun.sleep(0)
  expect(state.scheduled.at(-1)).toBe('已停止')
  expect(state.titles.at(-1)).toBe('新任务')
})

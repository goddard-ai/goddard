import { expect, test } from 'bun:test'
import type { NotificationThread, WakuClient } from '@waku/client'
import { createGithubInboxStore } from './github-inbox-store'

const thread = (id: string, unread = true): NotificationThread => ({
  id,
  repo: 'org/repo',
  repoUrl: 'https://github.com/org/repo',
  title: id,
  subjectType: 'pullRequest',
  reason: 'comment',
  number: 1,
  unread,
  updatedAt: 1,
})
const page = (threads: NotificationThread[]) => ({
  type: 'workspace',
  result: { type: 'notifications', poll: { status: 'changed', threads } },
})
const ack = { type: 'workspace', result: { type: 'ack' } }
const tick = () => new Promise((resolve) => setTimeout(resolve, 0))

test('a poll started before a read cannot restore the unread badge', async () => {
  let finishPoll!: (value: unknown) => void
  let finishWrite!: (value: unknown) => void
  const poll = new Promise((resolve) => {
    finishPoll = resolve
  })
  const write = new Promise((resolve) => {
    finishWrite = resolve
  })
  let count = 0
  const client = {
    request: (command: any) => {
      if (command.operation.type === 'markNotificationRead') return write
      count++
      if (count === 1) return Promise.resolve(page([thread('one')]))
      if (count === 2) return poll
      return Promise.resolve(page([thread('one', false)]))
    },
  } as unknown as WakuClient
  const store = createGithubInboxStore(client)
  store.start()
  await tick()
  store.refresh()
  const mutation = store.markRead('one')
  expect(store.getSnapshot().subjects.size).toBe(0)
  finishPoll(page([thread('one')]))
  await tick()
  expect(store.getSnapshot().threads[0]?.unread).toBe(false)
  finishWrite(ack)
  expect(await mutation).toBe(true)
  await tick()
  expect(store.getSnapshot().threads[0]?.unread).toBe(false)
  expect(count).toBe(3)
  store.stop()
})

test('a failed done restores the thread and requests an unconditional refresh', async () => {
  const calls: any[] = []
  let finishRefresh!: (value: unknown) => void
  const pending = new Promise((resolve) => {
    finishRefresh = resolve
  })
  const client = {
    request: (command: any) => {
      calls.push(command.operation)
      if (command.operation.type === 'markNotificationDone')
        return Promise.reject(new Error('offline'))
      if (calls.length === 1)
        return Promise.resolve({
          type: 'workspace',
          result: {
            type: 'notifications',
            poll: { status: 'changed', threads: [thread('one')], etag: 'v1' },
          },
        })
      return pending
    },
  } as unknown as WakuClient
  const store = createGithubInboxStore(client)
  store.start()
  await tick()
  expect(await store.markDone('one')).toBe(false)
  expect(store.getSnapshot().threads.map((item) => item.id)).toEqual(['one'])
  expect(store.getSnapshot().error).toBe('Could not update notifications.')
  expect(calls[2]).toMatchObject({ type: 'listNotifications', etag: null, if_modified_since: null })
  store.stop()
  finishRefresh(page([]))
})

test('changing show-read discards the in-flight unread-only page', async () => {
  let finishFirst!: (value: unknown) => void
  const first = new Promise((resolve) => {
    finishFirst = resolve
  })
  const calls: any[] = []
  const client = {
    request: (command: any) => {
      calls.push(command.operation)
      return calls.length === 1 ? first : Promise.resolve(page([thread('read', false)]))
    },
  } as unknown as WakuClient
  const store = createGithubInboxStore(client)
  store.start()
  store.setShowRead(true)
  finishFirst(page([thread('old')]))
  await tick()
  await tick()
  expect(calls[1]).toMatchObject({ type: 'listNotifications', all: true, etag: null })
  expect(store.getSnapshot().threads.map((item) => item.id)).toEqual(['read'])
  store.stop()
})

test('restarting after a pending write settles reloads without leaving triage disabled', async () => {
  let finishWrite!: (value: unknown) => void
  const write = new Promise((resolve) => {
    finishWrite = resolve
  })
  let polls = 0
  const client = {
    request: (command: any) => {
      if (command.operation.type === 'markNotificationRead') return write
      polls++
      return Promise.resolve(page([thread('one', polls === 1)]))
    },
  } as unknown as WakuClient
  const store = createGithubInboxStore(client)
  store.start()
  await tick()
  const mutation = store.markRead('one')
  store.stop()
  finishWrite(ack)
  await mutation
  store.start()
  await tick()
  expect(store.getSnapshot().mutating).toBe(false)
  expect(store.getSnapshot().threads[0]?.unread).toBe(false)
  expect(polls).toBe(2)
  store.stop()
})

test('repository read affects only that repository’s unread subjects', async () => {
  let finish!: (value: unknown) => void
  const write = new Promise((resolve) => {
    finish = resolve
  })
  const operations: string[] = []
  const other = { ...thread('other'), repo: 'other/repo', number: 2 }
  const client = {
    request: (command: any) => {
      operations.push(command.operation.type)
      return command.operation.type === 'listNotifications'
        ? Promise.resolve(page([thread('one'), other]))
        : write
    },
  } as unknown as WakuClient
  const store = createGithubInboxStore(client)
  store.start()
  await tick()
  const change = store.markRepoRead('org/repo')
  expect([...store.getSnapshot().subjects]).toEqual(['other/repo#2'])
  expect(operations).toContain('markRepoNotificationsRead')
  finish(ack)
  expect(await change).toBe(true)
  store.stop()
})

test('alert observers receive accepted polls, not optimistic or stale pages', async () => {
  let finishPoll!: (value: unknown) => void
  let finishWrite!: (value: unknown) => void
  const pendingPoll = new Promise((resolve) => {
    finishPoll = resolve
  })
  const pendingWrite = new Promise((resolve) => {
    finishWrite = resolve
  })
  let polls = 0
  const observed: string[] = []
  const client = {
    request: (command: any) => {
      if (command.operation.type === 'markNotificationRead') return pendingWrite
      polls++
      return polls === 1 ? Promise.resolve(page([thread('initial')])) : pendingPoll
    },
  } as unknown as WakuClient
  const store = createGithubInboxStore(client, (items) =>
    observed.push(items.map((item) => item.id).join(',')),
  )
  store.start()
  await tick()
  store.refresh()
  const mutation = store.markRead('initial')
  finishPoll(page([thread('stale')]))
  await tick()
  expect(observed).toEqual(['initial'])
  finishWrite(ack)
  await mutation
  store.stop()
})

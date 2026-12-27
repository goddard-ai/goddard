import { expect, test } from 'bun:test'
import type { Command, EventListener, SequencedEvent, WakuClient } from '@waku/client'
import {
  selectWatch,
  removeWatch,
  watchSession,
  watchLabel,
  type WatchSnapshot,
} from './friend-watch'
import { newTask } from './new-task'

const target = {
  nodeId: 'peer',
  originUrl: 'origin',
  sessionId: 'session',
  peerName: 'A',
}
function simulatedFeed(sessionId: string) {
  const snapshot = {
    ...newTask('repo'),
    id: sessionId,
    status: 'working',
    turns: [{ id: 'turn', status: 'running' }],
    messages: [
      { id: 'msg', role: 'assistant', turn_id: 'turn', content: 'Start', streaming: true },
    ],
  }
  let event!: EventListener
  let close!: (revoked: boolean) => void
  let resolve!: (value: unknown) => void
  const sent: Command[] = []
  const updates: WatchSnapshot[] = []
  let failures = 0
  const feed = {
    connected: true,
    subscribeConnectionState: () => () => {},
    connect: async () => {
      feed.connected = true
    },
    disconnect: () => {
      feed.connected = false
    },
    request: async (cmd: Command) => {
      sent.push(cmd)
      if (cmd.type === 'watchFriendSession')
        return new Promise((r) => {
          resolve = r
        })
      return { type: 'ack' }
    },
  }
  return {
    attach(receive: EventListener, end: typeof close) {
      event = receive
      close = end
      return feed
    },
    start(client: WakuClient) {
      return watchSession(
        client,
        { ...target, sessionId },
        (state) => updates.push(state),
        () => failures++,
      )
    },
    sent,
    updates,
    failures: () => failures,
    close: (revoked: boolean) => close(revoked),
    accept: () => resolve({ type: 'friendSession', session: snapshot }),
    deny: () => resolve({ type: 'rejected' }),
    emit(runtimeId: string, sequence: number, payload: string, kind = 'textDelta') {
      event({
        sessionId,
        runtimeId,
        epoch: 'epoch',
        sequence,
        event: { kind, payload },
      } as SequencedEvent)
    },
  }
}

function fixture(...ids: string[]) {
  const feeds = new Map([target.sessionId, ...ids].map((id) => [id, simulatedFeed(id)] as const))
  const client = {
    connected: true,
    subscribeConnectionState: () => () => {},
    friendSessionFeed(id: string, receive: EventListener, end: (revoked: boolean) => void) {
      return feeds.get(id)!.attach(receive, end)
    },
  } as unknown as WakuClient
  function start(id: string) {
    const feed = feeds.get(id)!
    return { ...feed, stop: feed.start(client) }
  }
  return { ...start(target.sessionId), start }
}

test('two feeds on one daemon can resolve out of order and detach independently', async () => {
  const first = fixture('second')
  const second = first.start('second')
  await Promise.resolve()
  second.accept()
  first.accept()
  await Bun.sleep(0)
  first.stop()
  await Bun.sleep(0)
  first.emit('one', 1, ' stale')
  second.emit('one', 1, ' live')
  expect(first.updates.at(-1)?.session.messages[0]?.content).toBe('Start')
  expect(second.updates.at(-1)?.session.messages[0]?.content).toBe('Start live')
  expect(first.sent.at(-1)).toEqual({ type: 'unwatchFriendSession', sessionId: 'session' })
  expect(second.sent.map((c) => c.type)).toEqual(['watchFriendSession'])
  second.stop()
  await Bun.sleep(0)
  expect(second.sent.at(-1)).toEqual({ type: 'unwatchFriendSession', sessionId: 'second' })
})

test('buffers early events, ignores replay and follows a new runtime until revoked', async () => {
  const f = fixture()
  await Promise.resolve()
  f.emit('one', 1, ' A')
  f.accept()
  await Bun.sleep(0)
  f.emit('one', 1, ' duplicate')
  f.emit('one', 2, '', 'processExited')
  f.emit('two', 1, ' B')
  expect(f.updates.at(-1)?.session.messages[0]?.content).toBe('Start A B')
  f.close(true)
  f.emit('two', 2, ' forbidden')
  expect(f.updates.at(-1)?.closed).toBe(true)
  expect(f.updates.at(-1)?.session.messages[0]?.content).toBe('Start A B')
  f.stop()
  await Bun.sleep(0)
  expect(f.sent.map((c) => c.type)).toEqual(['watchFriendSession'])
})

test('leaving during the snapshot detaches exactly once, without publishing late content', async () => {
  const f = fixture()
  await Promise.resolve()
  f.stop()
  f.stop()
  f.accept()
  await Bun.sleep(0)
  expect(f.updates).toEqual([])
  expect(f.sent).toEqual([
    { type: 'watchFriendSession', sessionId: 'session', originUrl: 'origin', nodeId: 'peer' },
    { type: 'unwatchFriendSession', sessionId: 'session' },
  ])
})

test('a rejected viewer cannot unwatch a session held by another client', async () => {
  const f = fixture()
  await Promise.resolve()
  f.deny()
  await Bun.sleep(0)
  f.stop()
  await Bun.sleep(0)
  expect(f.failures()).toBe(1)
  expect(f.sent.map((c) => c.type)).toEqual(['watchFriendSession'])
  expect(watchLabel('A', false)).toBe('The connection to this session ended.')
  expect(watchLabel('A', true)).toBe('A stopped sharing this session')
})

test('switching watches retains each subscription and stopping only drops its own row', () => {
  const client = {} as WakuClient
  const other = { ...target, sessionId: 'second' }
  const first = selectWatch(undefined, client, target)!
  const both = selectWatch(first, client, other)!
  expect(both.selected).toBe(other)
  const hidden = { ...both, selected: undefined }
  const back = selectWatch(hidden, client, { ...target })!
  expect(back.targets).toBe(both.targets)
  expect(back.selected).toBe(target)
  expect(removeWatch(back, other)?.selected).toBe(target)
  const remaining = removeWatch(back, target)!
  expect(remaining.targets).toEqual([other])
  expect(remaining.selected).toBeUndefined()
  expect(removeWatch(remaining, other)).toBeUndefined()
  const reopened = selectWatch(remaining, client, { ...target })!
  expect(removeWatch(reopened, target)).toBe(reopened)
})

test('session IDs cannot collide across shares and watches do not follow a daemon switch', () => {
  const client = {} as WakuClient
  const first = selectWatch(undefined, client, target)!
  const second = { ...target, nodeId: 'different' }
  expect(selectWatch(first, client, second)).toBeUndefined()
  expect(selectWatch(first, client, { ...target, originUrl: 'different' })).toBeUndefined()
  expect(selectWatch(first, {} as WakuClient, second)?.targets).toEqual([second])
})

test('a denied second snapshot leaves the original watch live and can be retried', async () => {
  const first = fixture('second')
  await Promise.resolve()
  first.accept()
  await Bun.sleep(0)
  const pending = first.start('second')
  await Promise.resolve()
  pending.deny()
  await Bun.sleep(0)
  expect(pending.failures()).toBe(1)
  expect(pending.updates).toEqual([])
  pending.stop()
  first.emit('one', 1, ' after denial')
  expect(first.updates.at(-1)?.session.messages[0]?.content).toBe('Start after denial')
  expect(first.sent.map((c) => c.type)).toEqual(['watchFriendSession'])
  const retry = first.start('second')
  await Bun.sleep(0)
  retry.accept()
  await Bun.sleep(0)
  expect(retry.updates.at(-1)?.session.id).toBe('second')
  expect(retry.sent.map((c) => c.type)).toEqual(['watchFriendSession', 'watchFriendSession'])
  retry.stop()
  first.stop()
})

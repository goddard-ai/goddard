import { expect, test } from 'bun:test'
import type { Command, EventListener, SequencedEvent, WakuClient } from '@waku/client'
import { watchSession, watchLabel, type WatchSnapshot } from './friend-watch'
import { newTask } from './new-task'

const target = { nodeId: 'peer', originUrl: 'origin', sessionId: 'session', peerName: 'A' }
function fixture() {
  const snapshot = {
    ...newTask('repo'),
    id: 'session',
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
    connect: async () => {},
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
  const client = {
    ...feed,
    friendSessionFeed(_: string, receive: EventListener, end: typeof close) {
      event = receive
      close = end
      return feed
    },
  } as unknown as WakuClient
  const stop = watchSession(
    client,
    target,
    (state) => updates.push(state),
    () => failures++,
  )
  return {
    stop,
    sent,
    updates,
    failures: () => failures,
    close,
    accept: () => resolve({ type: 'friendSession', session: snapshot }),
    deny: () => resolve({ type: 'rejected' }),
    emit(runtimeId: string, sequence: number, payload: string, kind = 'textDelta') {
      event({
        sessionId: 'session',
        runtimeId,
        epoch: 'epoch',
        sequence,
        event: { kind, payload },
      } as SequencedEvent)
    },
  }
}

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

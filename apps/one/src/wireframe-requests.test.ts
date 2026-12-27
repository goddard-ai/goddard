import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { wireframeDestination, wireframeRequests, wireframeReveal } from './wireframe-requests'

function host() {
  let listener: ((session: string, path: string) => void) | undefined
  const client = {
    connected: true,
    subscribeWireframePreviews(next: typeof listener) {
      listener = next
      return () => {
        listener = undefined
      }
    },
  }
  return {
    client: client as unknown as WakuClient,
    send(session: string, path: string) {
      listener?.(session, path)
    },
  }
}

test('a background task only opens its latest request on the owning daemon', () => {
  const local = host(),
    remote = host()
  let changes = 0
  const queue = wireframeRequests(() => changes++)
  queue.sync(new Set([local.client, remote.client]))
  remote.send('shared', 'old.wireframe.json')
  remote.send('shared', 'current.wireframe.html')
  local.send('shared', 'here.wireframe.json')
  expect(queue.take(local.client, 'foreground')).toBeUndefined()
  expect(queue.take(local.client, 'shared')).toBe('here.wireframe.json')
  expect(queue.take(remote.client, 'shared')).toBe('current.wireframe.html')
  expect(queue.take(remote.client, 'shared')).toBeUndefined()
  expect(changes).toBe(3)
  queue.stop()
})

test('retired remote connections and disabling the experiment invalidate pending previews', () => {
  const client = host(),
    replacement = host()
  let changes = 0
  const queue = wireframeRequests(() => changes++)
  queue.sync(new Set([client.client]))
  client.send('task', 'old.wireframe.html')
  queue.sync(new Set([replacement.client]))
  client.send('task', 'stale.wireframe.html')
  expect(queue.take(replacement.client, 'task')).toBeUndefined()
  replacement.send('task', 'new.wireframe.json')
  queue.stop()
  replacement.send('task', 'disabled.wireframe.html')
  queue.sync(new Set([replacement.client]))
  expect(queue.take(replacement.client, 'task')).toBeUndefined()
  expect(changes).toBe(2)
  queue.stop()
})

test('only exact plan companions use Boss files and invalid workspace paths never open', () => {
  for (const ext of ['json', 'html']) {
    expect(wireframeDestination('plans/task.wireframe.' + ext, 'plans/task.md')).toBe('plan')
    expect(wireframeDestination('docs/task.wireframe.' + ext, 'plans/task.md')).toBe('file')
  }
  expect(wireframeDestination('docs/Proposed UI.WIREFRAME.HTML')).toBe('file')
  for (const path of [
    'foo.md',
    '/ui.wireframe.html',
    'foo/../ui.wireframe.json',
    './ui.wireframe.html',
    'a//b.wireframe.html',
    'C:\\ui.wireframe.html',
    'a\0.wireframe.json',
    'file:///a.wireframe.html',
  ])
    expect(wireframeDestination(path)).toBeNull()
})

test('a plan request reveals once across tab remounts and can be repeated', () => {
  const reveal = wireframeReveal()
  expect(reveal()).toBeTrue()
  expect(reveal()).toBeFalse()
  expect(wireframeReveal()()).toBeTrue()
})

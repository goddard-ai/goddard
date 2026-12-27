import { expect, test } from 'bun:test'
import {
  appendDeepLinkPrompt,
  createDesktopLinkListener,
  desktopDeepLink,
  enqueueDesktopLink,
  linkedDraftReadiness,
} from './desktop-deep-link'

test('dispatches preview and production desktop links', () => {
  const taskId = '6e72122c-db05-47c2-b582-0044fde480e7'
  expect(desktopDeepLink(`goddard-preview://task/${taskId}`)).toEqual({
    kind: 'task', taskId, messageId: undefined,
  })
  expect(desktopDeepLink('goddard://new-task?prompt=Check+the+build%21')).toEqual({
    kind: 'new-task', prompt: 'Check the build!',
  })
  expect(desktopDeepLink('goddard-preview://new-task?prompt=%20')).toEqual({
    kind: 'new-task', prompt: undefined,
  })
  for (const url of ['goddard://connect', 'https://new-task', 'invalid']) {
    expect(desktopDeepLink(url)).toBeNull()
  }
})

test('appends a linked prompt as a separate paragraph', () => {
  expect(appendDeepLinkPrompt('Existing draft\n ', 'Linked prompt')).toBe('Existing draft\n\nLinked prompt')
  expect(appendDeepLinkPrompt('  ', 'Linked prompt')).toBe('Linked prompt')
})

test('preserves wrapped UUIDs from the original desktop URL', () => {
  const taskId = '6e72122c-db05-47c2-b582-0044fde480e7'
  const messageId = 'b8d53827-cf8a-47e4-b129-2e60373ab3f9'
  expect(desktopDeepLink(`goddard-preview://task/{${taskId}}?message=urn:uuid:${messageId}`))
    .toEqual({ kind: 'task', taskId, messageId })
})

test('native launch links precede live links and never replay on workspace remount', async () => {
  const listen = createDesktopLinkListener()
  const received: string[] = []
  const launch = 'goddard-preview://new-task?prompt=Launch'
  const warm = 'goddard-preview://new-task?prompt=Warm'
  const listeners = new Set<(url: string) => void>()
  const links = {
    initialURL: async () => launch,
    subscribe(listener: (url: string) => void) {
      listeners.add(listener)
      return () => { listeners.delete(listener) }
    },
  }
  const receive = (url: string) => received.push(url)
  listen(links, receive)()
  const stop = listen(links, receive)
  listeners.forEach((send) => send(warm))
  await Promise.resolve()
  stop()
  const remount = listen(links, receive)
  await Promise.resolve()
  listeners.forEach((send) => send(launch))
  remount()
  expect(received).toEqual([launch, warm, launch])
  expect(listeners.size).toBe(0)
})

test('a first live URL also returned as initial opens once and a failed lookup still drains events', async () => {
  const url = 'goddard-preview://new-task?prompt=Hello'
  for (const fail of [false, true]) {
    const received: string[] = []
    const stop = createDesktopLinkListener()({
      initialURL: () => fail ? Promise.reject(new Error('unavailable')) : Promise.resolve(url),
      subscribe(send) {
        send(url)
        send(url)
        return () => {}
      },
    }, (target) => received.push(target))
    await Promise.resolve()
    stop()
    expect(received).toEqual([url, url])
  }
})

test('a newer task supersedes delayed navigation without changing a queued draft destination', () => {
  const slow = desktopDeepLink('goddard-preview://task/6e72122c-db05-47c2-b582-0044fde480e7')!
  const local = desktopDeepLink('goddard-preview://task/b8d53827-cf8a-47e4-b129-2e60373ab3f9')!
  const draft = desktopDeepLink('goddard-preview://new-task?prompt=Review')!
  expect(enqueueDesktopLink([slow], local)).toEqual([local])
  expect(enqueueDesktopLink([slow, draft], local)).toEqual([slow, draft, local])
  expect(enqueueDesktopLink([draft, slow], local)).toEqual([draft, local])
  expect(enqueueDesktopLink([draft], draft)).toEqual([draft, draft])
})

test('a linked prompt waits only for its original draft and releases the queue on load failure', () => {
  const original = { store: {}, projectId: 'repo' }
  expect(linkedDraftReadiness(null, original, 'idle')).toBe('wait')
  expect(linkedDraftReadiness(original, original, 'loading')).toBe('wait')
  expect(linkedDraftReadiness(original, original, 'error')).toBe('unavailable')
  expect(linkedDraftReadiness(original, original, 'offline')).toBe('unavailable')
  expect(linkedDraftReadiness(original, { ...original, projectId: 'other' }, 'ready')).toBe('changed')
  expect(linkedDraftReadiness(original, { ...original, store: {} }, 'ready')).toBe('changed')
  expect(linkedDraftReadiness(original, original, 'ready')).toBe('ready')
  expect(linkedDraftReadiness(original, original, 'disabled')).toBe('ready')
})

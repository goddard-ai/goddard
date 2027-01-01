import { expect, test } from 'bun:test'
import {
  appendDeepLinkPrompt,
  bindWaitingPrompts,
  createDesktopLinkListener,
  desktopDeepLink,
  enqueueDesktopLink,
  finishDesktopLink,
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
  const { listen } = createDesktopLinkListener()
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
    const stop = createDesktopLinkListener().listen({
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

test('launch lookup and queued prompts survive a workspace remount in either order', async () => {
  for (const resolveWhileUnmounted of [false, true]) {
    const { listen, openURL } = createDesktopLinkListener()
    const launch = 'goddard-preview://new-task?prompt=First'
    const warm = 'goddard-preview://new-task?prompt=Second'
    const last = 'goddard-preview://new-task?prompt=Third'
    const received: string[] = []
    let reads = 0
    let emit: ((url: string) => void) | undefined
    const links = {
      async initialURL() {
        reads++
        return launch
      },
      subscribe(send: (url: string) => void) {
        emit = send
        return () => { emit = undefined }
      },
    }
    const stop = listen(links, () => { throw new Error('delivered to unmounted workspace') })
    openURL(warm)
    emit!(last)
    stop()
    if (resolveWhileUnmounted) await Promise.resolve()
    const cleanup = listen(links, (url) => received.push(url))
    await Promise.resolve()
    openURL(warm)
    cleanup()
    expect(emit).toBeUndefined()
    expect(reads).toBe(1)
    expect(received).toEqual([launch, warm, last, warm])
  }
})

test('an immediate subscription event follows a launch still waiting for a workspace', async () => {
  const { listen } = createDesktopLinkListener()
  const launch = 'goddard-preview://new-task?prompt=First'
  const warm = 'goddard-preview://new-task?prompt=Second'
  const received: string[] = []
  const initialURL = async () => launch
  listen({ initialURL, subscribe: () => () => {} }, (url) => received.push(url))()
  await Promise.resolve()
  const stop = listen({
    initialURL,
    subscribe(send) {
      send(warm)
      return () => {}
    },
  }, (url) => received.push(url))
  stop()
  expect(received).toEqual([launch, warm])
})

test('overlapping workspace listeners deliver once and release the native subscription', async () => {
  const { listen } = createDesktopLinkListener()
  const listeners = new Set<(url: string) => void>()
  const links = {
    initialURL: async () => null,
    subscribe(send: (url: string) => void) {
      listeners.add(send)
      return () => { listeners.delete(send) }
    },
  }
  const received: string[] = []
  const first = listen(links, (url) => received.push('first ' + url))
  const second = listen(links, (url) => received.push('second ' + url))
  await Promise.resolve()
  listeners.forEach((send) => send('A'))
  second()
  listeners.forEach((send) => send('B'))
  first()
  expect(received).toEqual(['second A', 'first B'])
  expect(listeners.size).toBe(0)
})

test('desktop app events survive either overlapping workspace closing and deliver once', async () => {
  for (const closeFirst of [true, false]) {
    const { listen, desktopCallback } = createDesktopLinkListener()
    const events = new Set<(url?: string) => void>()
    const links = { initialURL: async () => null, subscribe: () => () => {} }
    const received: string[] = []
    function mount(name: string) {
      const receive = (url: string) => { received.push(name + url) }
      const stop = listen(links, receive)
      const callback = desktopCallback(receive)
      events.add(callback)
      return () => {
        stop()
        events.delete(callback)
      }
    }
    const first = mount('first ')
    const second = mount('second ')
    await Promise.resolve()
    events.forEach(send => send('A'))
    if (closeFirst) first()
    else second()
    events.forEach(send => send('B'))
    events.forEach(send => send('B'))
    if (closeFirst) second()
    else first()
    const survivor = closeFirst ? 'second B' : 'first B'
    expect(received).toEqual(['second A', survivor, survivor])
    expect(events.size).toBe(0)
  }
})

test('desktop callbacks do not hide the first live Apple event from launch deduplication', async () => {
  const { listen, openURL } = createDesktopLinkListener()
  const received: string[] = []
  const desktop = 'goddard-preview://new-task?prompt=Desktop'
  const apple = 'goddard-preview://new-task?prompt=Apple'
  const stop = listen({
    initialURL: async () => apple,
    subscribe(send) {
      openURL(desktop)
      send(apple)
      send(apple)
      return () => {}
    },
  }, (url) => received.push(url))
  await Promise.resolve()
  stop()
  expect(received).toEqual([desktop, apple, apple])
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
  expect(linkedDraftReadiness(original, 'idle')).toBe('wait')
  expect(linkedDraftReadiness(original, 'loading', original)).toBe('wait')
  expect(linkedDraftReadiness(original, 'error', original)).toBe('unavailable')
  expect(linkedDraftReadiness(original, 'offline', original)).toBe('unavailable')
  expect(linkedDraftReadiness({ ...original, projectId: 'other' }, 'ready', original)).toBe('changed')
  expect(linkedDraftReadiness({ ...original, store: {} }, 'ready', original)).toBe('changed')
  expect(linkedDraftReadiness(original, 'ready', original)).toBe('ready')
  expect(linkedDraftReadiness(original, 'disabled', original)).toBe('ready')
})

test('queued prompts follow only the host and project opened by the preceding task link', () => {
  const task = desktopDeepLink('goddard-preview://task/6e72122c-db05-47c2-b582-0044fde480e7')!
  const prompt = desktopDeepLink('goddard-preview://new-task?prompt=First')!
  const second = desktopDeepLink('goddard-preview://new-task?prompt=Second')!
  const other = desktopDeepLink('goddard-preview://task/b8d53827-cf8a-47e4-b129-2e60373ab3f9')!
  const remote = { store: {}, projectId: 'project' }
  const pending = [task, prompt, second, other, prompt]
  const next = finishDesktopLink(pending, task, remote)
  for (const link of next.slice(0, 2)) {
    expect(linkedDraftReadiness(remote, 'ready', link.expectedDraft)).toBe('ready')
    expect(linkedDraftReadiness({ ...remote, store: {} }, 'ready', link.expectedDraft))
      .toBe('changed')
    expect(linkedDraftReadiness({ ...remote, projectId: 'other' }, 'loading', link.expectedDraft))
      .toBe('changed')
  }
  expect(next[2]).toBe(other)
  expect(next[3]).toBe(prompt)
  expect(next[3].expectedDraft).toBeUndefined()
  expect(finishDesktopLink(next, task)).toBe(next)
})

test('an unsuccessful task lookup never stages its queued prompt in the previous project', () => {
  const task = desktopDeepLink('goddard-preview://task/6e72122c-db05-47c2-b582-0044fde480e7')!
  const prompt = desktopDeepLink('goddard-preview://new-task?prompt=Review')!
  const previous = { store: {}, projectId: 'previous' }
  const [blocked] = finishDesktopLink([task, prompt], task)
  expect(linkedDraftReadiness(previous, 'ready', blocked.expectedDraft)).toBe('unavailable')
  const [fresh] = enqueueDesktopLink([], prompt)
  expect(linkedDraftReadiness(previous, 'ready', fresh.expectedDraft)).toBe('ready')
})

test('each queued prompt keeps the selection at delivery even after the first one fails', () => {
  const original = { store: {}, projectId: 'repo' }
  const switched = { store: {}, projectId: 'repo' }
  const prompt = desktopDeepLink('goddard-preview://new-task?prompt=Review')!
  const first = enqueueDesktopLink([], prompt, original)
  const both = enqueueDesktopLink(first, prompt, original)
  const remaining = finishDesktopLink(both, both[0]!)
  const [stale, fresh] = enqueueDesktopLink(remaining, prompt, switched)
  expect(linkedDraftReadiness(switched, 'ready', stale.expectedDraft)).toBe('changed')
  expect(linkedDraftReadiness(switched, 'ready', fresh.expectedDraft)).toBe('ready')
  expect(linkedDraftReadiness(original, 'ready', fresh.expectedDraft)).toBe('changed')
})

test('a pending task link takes precedence over the project visible at delivery', () => {
  const previous = { store: {}, projectId: 'old' }
  const opened = { store: {}, projectId: 'new' }
  const task = desktopDeepLink('goddard-preview://task/6e72122c-db05-47c2-b582-0044fde480e7')!
  const prompt = desktopDeepLink('goddard-preview://new-task?prompt=Review')!
  const pending = enqueueDesktopLink([task], prompt, previous)
  expect(finishDesktopLink(pending, task, opened)[0].expectedDraft).toBe(opened)
  expect(finishDesktopLink(pending, task)[0].expectedDraft).toBeNull()
})

test('cold launch binds waiting prompts up to the next task without changing known destinations', () => {
  const original = { store: {}, projectId: 'repo' }
  const other = { store: {}, projectId: 'elsewhere' }
  const task = desktopDeepLink('goddard-preview://task/6e72122c-db05-47c2-b582-0044fde480e7')!
  const prompt = desktopDeepLink('goddard-preview://new-task?prompt=Review')!
  const known = enqueueDesktopLink([], prompt, other)[0]
  const pending = [prompt, prompt, known, task, prompt]
  const next = bindWaitingPrompts(pending, original)
  expect(next[0].expectedDraft).toBe(original)
  expect(next[1].expectedDraft).toBe(original)
  expect(next[2]).toBe(known)
  expect(next[3]).toBe(task)
  expect(next[4]).toBe(prompt)
  expect(pending[0]).toBe(prompt)
})

test('desktop links keep working when macOS linking throws before returning a promise', () => {
  const { listen, desktopCallback, openURL } = createDesktopLinkListener()
  const received: string[] = []
  const receive = (url: string) => received.push(url)
  const unavailable = (): never => { throw new Error('native linking is unavailable') }
  const first = 'goddard-preview://new-task?prompt=First'
  const second = 'goddard-preview://new-task?prompt=Second'
  openURL(first)
  const stop = listen({ initialURL: unavailable, subscribe: unavailable }, receive)
  const desktop = desktopCallback(receive)
  desktop(second)
  stop()
  desktop(first)
  expect(received).toEqual([first, second])

  let removed = false
  const remount = listen({
    initialURL: unavailable,
    subscribe(send) {
      send(second)
      return () => { removed = true }
    },
  }, receive)
  remount()
  expect(received).toEqual([first, second, second])
  expect(removed).toBe(true)
})

test('launch and live links follow focus history across background mounts and window closure', async () => {
  const { listen, focus, desktopCallback } = createDesktopLinkListener()
  const received: string[] = []
  const native = new Set<(url: string) => void>()
  const desktop = new Set<(url?: string) => void>()
  const links = {
    initialURL: async () => 'launch',
    subscribe(send: (url: string) => void) {
      native.add(send)
      return () => { native.delete(send) }
    },
  }
  function mount(name: string) {
    const receive = (url: string) => { received.push(name + url) }
    const stop = listen(links, receive)
    const callback = desktopCallback(receive)
    desktop.add(callback)
    return {
      activate: () => focus(receive),
      close() {
        desktop.delete(callback)
        stop()
      },
    }
  }
  const first = mount('first ')
  const second = mount('second ')
  first.activate()
  const background = mount('background ')
  await Promise.resolve()
  desktop.forEach(send => send('A'))
  second.activate()
  native.forEach(send => send('B'))
  first.activate()
  native.forEach(send => send('C'))
  first.close()
  first.activate()
  desktop.forEach(send => send('D'))
  second.close()
  native.forEach(send => send('E'))
  background.close()
  expect(received).toEqual(['first launch', 'first A', 'second B', 'first C', 'second D', 'background E'])
  expect(native.size).toBe(0)
})

test('app subscription holds launch and live links across periods with no workspace', async () => {
  const { start, listen } = createDesktopLinkListener()
  const launch = 'goddard-preview://new-task?prompt=Launch'
  const task = 'goddard-preview://task/6e72122c-db05-47c2-b582-0044fde480e7'
  const prompt = 'goddard-preview://new-task?prompt=Review'
  const listeners = new Set<(url: string) => void>()
  const emit = (url: string) => listeners.forEach((send) => send(url))
  let reads = 0
  const links = {
    async initialURL() {
      reads++
      return launch
    },
    subscribe(send: (url: string) => void) {
      listeners.add(send)
      return () => { listeners.delete(send) }
    },
  }
  start(links)
  start(links)
  expect(listeners.size).toBe(1)
  emit(launch)
  emit(prompt)
  const first: string[] = []
  const stop = listen(links, (url) => first.push(url))
  await Promise.resolve()
  stop()
  emit(task)
  emit(prompt)
  emit(prompt)
  expect(first).toEqual([launch, prompt])
  const second: string[] = []
  listen(links, (url) => second.push(url))()
  expect(second).toEqual([task, prompt, prompt])
  expect(reads).toBe(1)
})

test('native startup failure retries subscription before reading the launch URL', async () => {
  const { start, listen } = createDesktopLinkListener()
  const url = 'goddard-preview://new-task?prompt=Later'
  const received: string[] = []
  let available = false
  const links = {
    async initialURL() {
      return available ? url : null
    },
    subscribe(send: (url: string) => void) {
      if (!available) throw new Error('still starting')
      send(url)
      return () => {}
    },
  }
  start(links)
  available = true
  const stop = listen(links, (value) => received.push(value))
  await Promise.resolve()
  stop()
  expect(received).toEqual([url])
})

test('projectless creation carries only matching queued prompts into the new draft', () => {
  const store = {}
  const created = { store, projectId: 'created' }
  const other = { store, projectId: 'selected-later' }
  const remote = { store: {}, projectId: 'old' }
  const prompt = desktopDeepLink('goddard-preview://new-task?prompt=Review')!
  const task = desktopDeepLink('goddard-preview://task/6e72122c-db05-47c2-b582-0044fde480e7')!
  for (const previous of [{ store }, { store, projectId: 'old' }]) {
    const launch = bindWaitingPrompts([prompt, prompt], previous)
    const pending = [
      ...enqueueDesktopLink(launch, prompt, { ...previous }),
      { ...prompt, expectedDraft: other },
      { ...prompt, expectedDraft: remote },
      { ...prompt, expectedDraft: null },
      task,
      { ...prompt, expectedDraft: previous },
    ]
    const next = finishDesktopLink(pending, pending[0], created)
    expect(next.map((link) => link.expectedDraft)).toEqual([
      created, created, other, remote, null, undefined, previous,
    ])
    expect(linkedDraftReadiness(created, 'ready', next[0].expectedDraft)).toBe('ready')
    expect(linkedDraftReadiness(other, 'ready', next[1].expectedDraft)).toBe('changed')
    expect(finishDesktopLink(pending, pending[0])[0].expectedDraft).toBe(previous)
  }
})

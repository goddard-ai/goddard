import type { BossSpeechRequest } from '@waku/client'

type Access = 'granted' | 'denied' | 'undetermined'
type Listener = (event: 'heard' | 'ended') => void
type Speech<Host> = { host: Host; request: BossSpeechRequest }

export type ConsentPorts<Host> = {
  microphone(): Access
  authorize(): Promise<boolean>
  listen(callback: Listener): () => void
  offer(accept: () => void, duration: number): () => void
  open(host: Host): void
  dispatch(host: Host, request: BossSpeechRequest): void
  expire(callback: () => void, delay: number): () => void
}

// The recognition window, toast and waiting utterances have independent
// lifetimes. Even after both timers expire, entering a Boss chat grants
// consent for that host's pending speech.
export function speechConsent<Host>(ports: ConsentPorts<Host>) {
  let waiting: Speech<Host>[] = []
  let generation = 0
  let restarts = 0
  let listening = 0
  let windowId = 0
  let asking = false
  let stop: (() => void) | undefined
  let cancel: (() => void) | undefined
  let hide: (() => void) | undefined

  function disarm() {
    windowId++
    listening++
    const release = stop
    stop = undefined
    release?.()
    cancel?.()
    cancel = undefined
  }
  function reset() {
    generation++
    asking = false
    waiting = []
    disarm()
    hide?.()
    hide = undefined
  }
  function play(queue: Speech<Host>[]) {
    for (const { host, request } of queue) ports.dispatch(host, request)
  }
  function accept(open: boolean) {
    const queue = waiting
    if (!queue.length) return
    reset()
    if (open) ports.open(queue[0]!.host)
    play(queue)
  }
  function recognize() {
    const attempt = ++listening
    const release = ports.listen((event) => {
      if (attempt !== listening || !waiting.length) return
      if (event === 'heard') return accept(false)
      if (restarts >= 3) return disarm()
      restarts++
      listening++
      const previous = stop
      stop = undefined
      previous?.()
      recognize()
    })
    if (attempt === listening) stop = release
    else release()
  }
  function arm() {
    disarm()
    restarts = 0
    const window = windowId
    cancel = ports.expire(() => {
      if (window === windowId) disarm()
    }, 60_000)
    recognize()
  }
  function permission() {
    if (asking) return
    asking = true
    const visit = generation
    void ports.authorize().then(
      (granted) => {
        if (visit !== generation) return
        asking = false
        if (granted) arm()
        else accept(false)
      },
      () => {
        // A failed permission request leaves explicit click/chat consent available.
        if (visit === generation) asking = false
      },
    )
  }
  function receive(host: Host, request: BossSpeechRequest, inChat: boolean) {
    if (!request.parts.length) return
    const access = ports.microphone()
    if (inChat || access === 'denied') return ports.dispatch(host, request)
    if (waiting.length === 8) waiting.shift()
    waiting.push({ host, request })
    if (waiting.length === 1) {
      const visit = generation
      hide = ports.offer(() => {
        if (visit === generation) accept(true)
      }, 10_000)
    }
    if (access === 'undetermined') permission()
    else arm()
  }
  function remove(host: Host, consent: boolean) {
    const ready = waiting.filter((item) => item.host === host)
    waiting = waiting.filter((item) => item.host !== host)
    if (!waiting.length) reset()
    if (consent) play(ready)
  }
  return {
    receive,
    enter: (host: Host) => remove(host, true),
    disconnect: (host: Host) => remove(host, false),
    reset,
  }
}

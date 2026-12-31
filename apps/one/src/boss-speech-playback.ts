import type { BossSpeechRequest, WakuClient } from '@waku/client'
import { speechConsent, type ConsentPorts } from './speech-consent'
import { synthesizeSpeech, type SpeechGateway } from './speech-gateway'

type Host = Pick<WakuClient, 'request' | 'connected'>
type Clip<T> = { host: T; bytes: ArrayBuffer }
type Transport = { pause(): void; resume(): void; stop(): void }

type PlaybackPorts<T extends Host> = Omit<ConsentPorts<T>, 'dispatch'> & {
  gateway(): SpeechGateway | null
  play(bytes: ArrayBuffer, done: () => void): Transport | null
  resolve?: typeof synthesizeSpeech
}

export function bossSpeechPlayback<T extends Host>(ports: PlaybackPorts<T>) {
  const jobs = new Map<AbortController, T>()
  let queue: Clip<T>[] = []
  let last: { host: T; clips: Clip<T>[] } | undefined
  let active: { host: T; player: Transport; paused: boolean } | undefined
  let visit = 0

  function pump() {
    if (active) return
    while (queue.length) {
      const { host, bytes } = queue.shift()!
      if (!host.connected) continue
      const token = ++visit
      const player = ports.play(bytes, () => {
        if (token !== visit) return
        active = undefined
        pump()
      })
      if (!player) continue
      active = { host, player, paused: false }
      break
    }
  }

  async function dispatch(host: T, request: BossSpeechRequest) {
    const gateway = ports.gateway()
    if (!gateway || !host.connected) return
    const job = new AbortController()
    jobs.set(job, host)
    const utterance = (last = { host, clips: [] as Clip<T>[] })
    try {
      const resolve = ports.resolve ?? synthesizeSpeech
      const parts = await resolve(host, gateway, request.parts, job.signal)
      if (job.signal.aborted || !host.connected || !ports.gateway()) return
      utterance.clips = parts.map((bytes) => ({ host, bytes }))
      queue.push(...utterance.clips)
      pump()
    } catch {
      if (last === utterance) last = undefined
    } finally {
      jobs.delete(job)
    }
  }
  const consent = speechConsent<T>({ ...ports, dispatch })

  function remove(host?: T) {
    if (host) consent.disconnect(host)
    else consent.reset()
    for (const [job, owner] of jobs) if (!host || owner === host) job.abort()
    queue = queue.filter((item) => host && item.host !== host)
    if (!host || last?.host === host) last = undefined
    if (active && (!host || active.host === host)) {
      visit++
      active.player.stop()
      active = undefined
      pump()
    }
  }
  function toggle(host: T) {
    if (active?.host === host) {
      if (active.paused) active.player.resume()
      else active.player.pause()
      active.paused = !active.paused
    } else if (last?.host === host && !queue.some((item) => item.host === host)) {
      queue.unshift(...last.clips)
      pump()
    }
  }
  return {
    receive(host: T, request: BossSpeechRequest, inChat: boolean) {
      if (host.connected && ports.gateway()) consent.receive(host, request, inChat)
    },
    enter: consent.enter,
    disconnect: (host: T) => remove(host),
    reset: () => remove(),
    toggle,
  }
}

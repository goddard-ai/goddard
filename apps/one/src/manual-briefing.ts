import { atomVisibleText, type WakuClient } from '@waku/client'
import { proxy } from 'onyxia/valtio'
import type { TranscriptRow } from './transcript-rows'
import { generateBriefing, speechEngine } from './speech-gateway'
import type { VoiceBriefingSettings } from './voice-briefing-settings'

export type Reply = { id: string; text: string }
type Player = { stop(): void; pause(): void; resume(): void; remaining(): number }
type Ports = {
  client: Pick<WakuClient, 'request' | 'connected'>
  deferBriefing?(run: () => void, signal: AbortSignal): boolean
  playback?(active: boolean): void
  play(audio: ArrayBuffer, volume: number, done: () => void): Player | null
  error(key: 'errors.voice_briefing' | 'errors.voice_briefing_playback'): void
  phonon?: import('./phonon').Phonon
  generate?: typeof generateBriefing
}

export function briefingReply(row: TranscriptRow): Reply | null {
  if (
    row.kind !== 'message' ||
    row.message.role !== 'assistant' ||
    row.message.streaming ||
    row.message.hidden ||
    row.partial ||
    row.payload?.truncated ||
    row.payload?.available === false
  )
    return null
  const text = atomVisibleText(row.message.display_content ?? row.message.content)
  return text ? { id: row.message.id, text } : null
}

// Count Unicode scalars like Rust's str::chars without copying a large reply's prefix.
export function briefingTail(text: string) {
  let start = text.length
  for (let count = 0; count < 24000 && start > 0; count++) {
    const last = text.charCodeAt(--start)
    if (last >= 0xdc00 && last <= 0xdfff && start > 0) {
      const before = text.charCodeAt(start - 1)
      if (before >= 0xd800 && before <= 0xdbff) start--
    }
  }
  return text.slice(start)
}

export function manualBriefing(ports: Ports) {
  const engine = (settings: VoiceBriefingSettings) => speechEngine(settings, ports.phonon)
  const state = proxy({
    pending: {} as Record<string, boolean>,
    generated: {} as Record<string, boolean>,
    latest: '',
  })
  const transport = proxy({ active: false, paused: false, remaining: 0, waiting: false })
  const jobs = new Map<string, AbortController>()
  const clips = new Map<string, ArrayBuffer>()
  let active: { audio: ArrayBuffer; player: Player } | undefined
  let timer: ReturnType<typeof setInterval> | undefined
  let settings: VoiceBriefingSettings | undefined
  let scope = ''
  let latest: Reply | null = null
  let skipWaiting: (() => void) | undefined
  let automatic = false
  let manualAction: ((id: string) => boolean) | undefined
  let generation = 0
  function stop(replacing = false) {
    automatic = false
    generation++
    clearInterval(timer)
    active?.player.stop()
    active = undefined
    transport.active = false
    transport.paused = false
    transport.remaining = 0
    if (!replacing) ports.playback?.(false)
  }
  function tick() {
    if (active) transport.remaining = Math.floor(Math.max(0, active.player.remaining()))
  }
  function play(audio: ArrayBuffer, auto = false) {
    if (!settings) return
    stop(true)
    const token = generation
    ports.playback?.(true)
    const player = ports.play(audio, settings.voice_briefing_volume, () => {
      if (token === generation) stop()
    })
    if (!player) {
      ports.playback?.(false)
      if (!auto) ports.error('errors.voice_briefing_playback')
      return
    }
    automatic = auto
    active = { audio, player }
    transport.active = true
    tick()
    timer = setInterval(tick, 250)
  }
  function toggle() {
    automatic = false
    if (!active) return
    if (transport.paused) active.player.resume()
    else active.player.pause()
    transport.paused = !transport.paused
    tick()
  }
  function cancel(key: string) {
    jobs.get(key)?.abort()
    jobs.delete(key)
    delete state.pending[key]
  }
  function leave() {
    for (const key of jobs.keys()) cancel(key)
    latest = null
    state.latest = ''
  }
  function reset() {
    leave()
    stop()
    clips.clear()
    state.generated = {}
    settings = undefined
    scope = ''
  }
  function configure(next: VoiceBriefingSettings, session: string) {
    if (!next.voice_briefing_enabled) return reset()
    if (scope !== session) {
      leave()
      stop()
    }
    if (settings && JSON.stringify(engine(settings)) !== JSON.stringify(engine(next))) {
      const selected = latest
      reset()
      select(selected)
    }
    scope = session
    settings = next
  }
  function select(reply: Reply | null) {
    latest = reply
    state.latest = reply?.id ?? ''
  }
  function keyFor(id: string) {
    return JSON.stringify([scope, id])
  }
  function cache(key: string, audio: ArrayBuffer) {
    clips.set(key, audio)
    state.generated[key] = true
    if (clips.size > 8) {
      const oldest = clips.keys().next().value!
      clips.delete(oldest)
      delete state.generated[oldest]
    }
  }
  async function request(reply: Reply) {
    if (!settings || !scope || !ports.client.connected) return
    if (manualAction?.(reply.id)) return
    const key = keyFor(reply.id)
    if (jobs.has(key)) return cancel(key)
    const clip = clips.get(key)
    if (clip) return play(clip)
    const gateway = engine(settings)
    if (!gateway) return ports.error('errors.voice_briefing')
    const job = new AbortController()
    jobs.set(key, job)
    state.pending[key] = true
    try {
      const result = await (ports.generate ?? generateBriefing)(
        ports.client,
        gateway,
        settings.voice_briefing_summary_model,
        settings.voice_briefing_summary_instructions,
        briefingTail(reply.text),
        job.signal,
      )
      if (job.signal.aborted || !ports.client.connected) return
      if (!result) return ports.error('errors.voice_briefing')
      cache(key, result.audio)
      play(result.audio)
    } catch {
      if (!job.signal.aborted) ports.error('errors.voice_briefing')
    } finally {
      if (jobs.get(key) === job) cancel(key)
    }
  }
  return {
    state,
    transport,
    engine,
    deferBriefing: ports.deferBriefing,
    onManual(action?: (id: string) => boolean) {
      manualAction = action
    },
    pending(id: string) {
      // Navigation may have moved the player to another scope by cleanup.
      const key = keyFor(id)
      state.pending[key] = true
      return () => {
        if (!jobs.has(key)) delete state.pending[key]
      }
    },
    waiting(skip?: () => void) {
      skipWaiting = skip
      transport.waiting = !!skip
    },
    skip() {
      if (active) stop()
      else skipWaiting?.()
    },
    prepared(id: string, audio: ArrayBuffer) {
      cache(keyFor(id), audio)
    },
    autoplay(id: string, audio: ArrayBuffer) {
      if (!active && !jobs.size && settings?.voice_briefing_autoplay && scope) {
        cache(keyFor(id), audio)
        play(audio, true)
      }
    },
    quiet(enabled: boolean) {
      if (!active || !automatic || transport.paused === enabled) return
      if (enabled) active.player.pause()
      else active.player.resume()
      transport.paused = enabled
      tick()
    },
    stopAutomatic() {
      if (automatic) stop()
    },
    configure,
    reset,
    select,
    keyFor,
    request,
    stop: () => stop(),
    toggle,
    restart() {
      if (active) play(active.audio)
    },
    requestLatest(id: string) {
      if (latest?.id === id) return request(latest)
    },
  }
}
export type ManualBriefing = ReturnType<typeof manualBriefing>

import type { WakuClient } from '@waku/client'
import { AVCaptureDevice } from 'one/macos/AVFoundation'
import { Bundle, NotificationCenter, ProcessInfo } from 'one/macos/Foundation'
import { useLayoutEffect, useRef, useState } from 'react'
import { bossSpeechPlayback, type BossTransport } from './boss-speech-playback'
import { isPackagedPreview } from './desktop-directory.macos'
import { phonon } from './phonon-native.macos'
import { resolveBossSpeech } from './speech-library'
import { speechStorage } from './speech-storage.macos'
import { speechEngine } from './speech-gateway'
import { playSpeechClip } from './speech-player.macos'
import type { VoiceBriefingSettings } from './voice-briefing-settings'

function expire(callback: () => void, delay: number) {
  const timer = setTimeout(callback, delay)
  return () => clearTimeout(timer)
}

function observeVoice(
  kind: 'Consent' | 'Ambient',
  uid: () => string,
  events: Record<string, () => void>,
) {
  const token = crypto.randomUUID()
  const center = NotificationCenter.default
  const cleanup: (() => void)[] = []
  function stop() {
    for (const release of cleanup.splice(0)) release()
  }
  try {
    const path = isPackagedPreview()
      ? Bundle.main.builtInPlugInsPath + '/VoiceConsent.bundle'
      : ProcessInfo.processInfo.environment.GODDARD_ONE_VOICE_CONSENT
    const plugin = path && Bundle.initPath(path)
    if (!plugin) return stop
    if (!plugin.isLoaded) plugin.loadAndReturnError()
    const prefix = 'Goddard' + kind
    for (const [event, callback] of Object.entries(events)) {
      const observer = center.addObserver(prefix + event, null, null, (note) => {
        if (note.object === token) callback()
      })
      cleanup.push(() => center.removeObserver(observer))
    }
    cleanup.push(() => center.postNameObject(prefix + 'Stop', token))
    const start = () => center.postNameObject(prefix + 'Start', JSON.stringify([token, uid()]))
    start()
    if (kind === 'Ambient') {
      const renewal = setInterval(start, 10000)
      cleanup.push(() => clearInterval(renewal))
    }
  } catch {
    // Click consent and playback stay available without a native listener.
    stop()
  }
  return stop
}

export function useBossSpeech(
  preferences: {
    voiceBriefing: VoiceBriefingSettings
    completionSoundVolume: number
    voiceInputDeviceUid: string
  },
  owner: string,
  clients: Map<WakuClient, (() => Promise<string | null>) | null>,
  chat: WakuClient | undefined,
  open: (client: WakuClient) => void,
) {
  const settings = preferences.voiceBriefing
  const [transport, setTransport] = useState<BossTransport<WakuClient> | null>(null)
  const [offer, setOffer] = useState<{ accept(): void } | null>(null)
  const latest = useRef({ preferences, open, clients })
  const [player] = useState(() =>
    bossSpeechPlayback<WakuClient>({
      transport: setTransport,
      async resolve(host, engine, parts, signal) {
        const identify = latest.current.clients.get(host)
        if (identify === undefined) return []
        // A retired remote must never fall back to the local library.
        const scope = identify && (await identify())
        if ((identify && !scope) || signal.aborted) return []
        const storage = await speechStorage(engine, scope).catch(() => null)
        if (signal.aborted || !host.connected) return []
        return resolveBossSpeech(storage, host, engine, parts, signal)
      },
      gateway() {
        const config = latest.current.preferences.voiceBriefing
        return config.voice_briefing_enabled ? speechEngine(config, phonon) : null
      },
      play: (bytes, done) =>
        playSpeechClip(bytes, latest.current.preferences.completionSoundVolume, done),
      microphone() {
        const status = AVCaptureDevice.authorizationStatus('audio')
        return status === 'authorized'
          ? 'granted'
          : status === 'notDetermined'
            ? 'undetermined'
            : 'denied'
      },
      authorize: async () => {
        if (!Bundle.main.object('NSMicrophoneUsageDescription'))
          throw Error('Microphone unavailable')
        return AVCaptureDevice.requestAccess('audio')
      },
      listen: (callback) =>
        observeVoice('Consent', () => latest.current.preferences.voiceInputDeviceUid, {
          Heard: () => callback('heard'),
          Ended: () => callback('ended'),
        }),
      monitor() {
        let until = 0
        const stop = observeVoice('Ambient', () => latest.current.preferences.voiceInputDeviceUid, {
          Busy: () => {
            until = performance.now() + 1500
          },
          Quiet: () => {
            until = 0
          },
        })
        return { stop, busy: () => performance.now() < until }
      },
      offer(accept, duration) {
        const action = { accept }
        setOffer(action)
        const hide = () => setOffer((current) => (current === action ? null : current))
        const cancel = expire(hide, duration)
        return () => {
          cancel()
          hide()
        }
      },
      expire,
      open: (client) => latest.current.open(client),
    }),
  )
  const previous = useRef<WakuClient[]>([])
  const engine = settings.voice_briefing_enabled
    ? JSON.stringify(speechEngine(settings, phonon))
    : ''
  useLayoutEffect(() => () => player.reset(), [player, owner, engine])
  useLayoutEffect(() => {
    if (latest.current.preferences.voiceInputDeviceUid !== preferences.voiceInputDeviceUid)
      NotificationCenter.default.postNameObject('GoddardVoiceDevice', preferences.voiceInputDeviceUid)
    latest.current = { preferences, open, clients }
    for (const client of previous.current) if (!clients.has(client)) player.disconnect(client)
    previous.current = Array.from(clients.keys())
    if (chat && clients.has(chat)) player.enter(chat)
  }, [clients, chat, open, preferences, player])
  return { player, transport, offer, dismiss: () => setOffer(null) }
}

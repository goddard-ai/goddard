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

function listen(callback: (event: 'heard' | 'ended') => void) {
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
    for (const event of ['heard', 'ended'] as const) {
      const name = event === 'heard' ? 'GoddardConsentHeard' : 'GoddardConsentEnded'
      const observer = center.addObserver(name, null, null, (note) => {
        if (note.object === token) callback(event)
      })
      cleanup.push(() => center.removeObserver(observer))
    }
    cleanup.push(() => center.postNameObject('GoddardConsentStop', token))
    center.postNameObject('GoddardConsentStart', token)
  } catch {
    // Chat entry and the toast remain available without a native listener.
    stop()
  }
  return stop
}

export function useBossSpeech(
  settings: VoiceBriefingSettings,
  owner: string,
  clients: Map<WakuClient, (() => Promise<string | null>) | null>,
  chat: WakuClient | undefined,
  open: (client: WakuClient) => void,
) {
  const [transport, setTransport] = useState<BossTransport<WakuClient> | null>(null)
  const [offer, setOffer] = useState<{ accept(): void } | null>(null)
  const latest = useRef({ settings, open, clients })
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
        const config = latest.current.settings
        return config.voice_briefing_enabled ? speechEngine(config, phonon) : null
      },
      play: (bytes, done) =>
        playSpeechClip(bytes, latest.current.settings.voice_briefing_volume, done),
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
      listen,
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
    latest.current = { settings, open, clients }
    for (const client of previous.current) if (!clients.has(client)) player.disconnect(client)
    previous.current = Array.from(clients.keys())
    if (chat && clients.has(chat)) player.enter(chat)
  }, [clients, chat, open, settings, player])
  return { player, transport, offer, dismiss: () => setOffer(null) }
}

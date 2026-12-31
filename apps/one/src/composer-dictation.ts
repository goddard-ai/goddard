import type { WakuClient } from '@waku/client'
import { proxy } from 'onyxia/valtio'
import { desktopText, type DesktopLocale } from './desktop-language'

export type DictationCapture = {
  finish(): Int16Array
  cancel(): void
}

export type DictationMicrophone = {
  authorize(): Promise<boolean>
  start(): DictationCapture
}

type Desktop = Pick<WakuClient, 'connected' | 'request'>
type Phase = 'idle' | 'preparing' | 'recording' | 'transcribing' | 'error'

// Keep the samples out of Valtio, draft persistence and the task's remote
// connection. Only the local desktop daemon owns the Whistle model.
export function createComposerDictation(microphone: DictationMicrophone) {
  const state = proxy({
    phase: 'idle' as Phase,
    error: '',
    downloaded: false,
    downloading: false,
    downloadError: '',
  })
  let client: Desktop | null = null
  let locale: DesktopLocale = 'en'
  let owner: string | undefined
  let target: { id: string; insert(text: string): boolean } | undefined
  let capture: DictationCapture | undefined
  let audio: Int16Array | undefined
  let generation = 0
  let connection = 0

  function fail(message: string) {
    state.phase = 'error'
    state.error = message
  }

  function reset() {
    generation++
    const active = capture
    capture = undefined
    audio = undefined
    owner = undefined
    state.phase = 'idle'
    state.error = ''
    active?.cancel()
  }

  function connect(next: Desktop | null, language: DesktopLocale) {
    locale = language
    if (next === client) return
    reset()
    connection++
    client = next
    state.downloaded = false
    state.downloading = false
    state.downloadError = ''
  }

  async function download() {
    const desktop = client
    if (!desktop?.connected || state.downloading) return false
    const visit = connection
    state.downloading = true
    state.downloadError = ''
    try {
      const result = await desktop.request({ type: 'downloadWhistleModel' })
      if (visit !== connection) return false
      if (result.type === 'whistleStatus' && result.available && result.downloaded) {
        state.downloaded = true
        return true
      }
      state.downloadError = desktopText(
        locale,
        result.type === 'whistleStatus' && !result.available
          ? 'settings.composer_dictation_unavailable'
          : 'settings.composer_dictation_download_failed',
      )
    } catch (error) {
      if (visit === connection)
        state.downloadError = desktopText(locale, 'settings.composer_dictation_download_error', {
          error: String(error),
        })
    } finally {
      if (visit === connection) state.downloading = false
    }
    return false
  }

  function parked() {
    fail(desktopText(locale, 'composer.dictation_return_to_retry'))
  }

  async function transcribe() {
    const pcm = audio
    const desktop = client
    if (!pcm || !desktop?.connected || !target || owner !== target.id) return parked()
    const visit = ++generation
    state.phase = 'transcribing'
    const parts: string[] = []
    try {
      // Match GPUI's margin below the daemon's 30-second request limit.
      const samples = 16_000 * 28
      for (let i = 0; i < pcm.length; i += samples) {
        const result = await desktop.request({
          type: 'transcribe',
          pcm: Array.from(pcm.subarray(i, i + samples)),
        })
        if (visit !== generation) return
        if (result.type !== 'transcription')
          throw new Error(desktopText(locale, 'composer.dictation_unexpected_response'))
        if (result.text.trim()) parts.push(result.text.trim())
      }
      if (!parts.length) {
        audio = undefined
        return fail(desktopText(locale, 'composer.dictation_not_recognized'))
      }
      if (!target || target.id !== owner || !target.insert(parts.join(' '))) return parked()
      reset()
    } catch (error) {
      if (visit === generation)
        fail(
          `${error instanceof Error ? error.message : String(error)}. ${desktopText(locale, 'composer.dictation_retry')}`,
        )
    }
  }

  function finish() {
    const active = capture
    capture = undefined
    try {
      audio = active?.finish()
    } catch {
      audio = undefined
    }
    if (!audio?.length) {
      audio = undefined
      fail(desktopText(locale, 'composer.dictation_no_audio'))
      return false
    }
    return true
  }

  function bind(id: string, insert: (text: string) => boolean) {
    const binding = { id, insert }
    target = binding
    return () => {
      if (target !== binding) return
      target = undefined
      generation++
      if (capture) finish()
      if (audio) parked()
      else reset()
    }
  }

  async function toggle() {
    const desktop = client
    if (
      !target ||
      !desktop?.connected ||
      state.phase === 'preparing' ||
      state.phase === 'transcribing'
    )
      return
    if (capture && !finish()) return
    if (audio) return transcribe()
    if (state.downloading) return
    owner = target.id
    const visit = ++generation
    state.phase = 'preparing'
    state.error = ''
    try {
      const status = await desktop.request({ type: 'getWhistleStatus' })
      if (visit !== generation) return
      if (status.type !== 'whistleStatus' || !status.available)
        return fail(desktopText(locale, 'settings.composer_dictation_unavailable'))
      state.downloaded = status.downloaded
      if (!status.downloaded) {
        const ready = await download()
        if (visit !== generation) return
        if (!ready) return fail(state.downloadError)
      }
      const granted = await microphone.authorize()
      if (visit !== generation) return
      if (!granted) return fail(desktopText(locale, 'composer.dictation_mic_denied'))
      if (!desktop.connected) return reset()
      try {
        capture = microphone.start()
      } catch {
        return fail(desktopText(locale, 'composer.dictation_capture_failed'))
      }
      state.phase = 'recording'
    } catch (error) {
      if (visit === generation)
        fail(
          error instanceof Error
            ? error.message
            : desktopText(locale, 'composer.dictation_capture_failed'),
        )
    }
  }

  return { state, connect, bind, toggle, download, reset }
}

export type ComposerDictation = ReturnType<typeof createComposerDictation>

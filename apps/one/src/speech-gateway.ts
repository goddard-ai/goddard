import type { Phonon } from './phonon'
import type { VoiceBriefingSettings } from './voice-briefing-settings'
import type { WakuClient } from '@waku/client'

// Persisted model names and voice-map keys match VoiceBriefingTtsModel.
// The voice-map key stays canonical even when OpenRouter spells a slug differently.
export const speechModelIds = {
  flash: 'google/gemini-3.8-flash-tts',
  flash_lite: 'google/gemini-3.8-flash-lite-tts',
  open_ai: 'openai/tts-1',
  open_ai_hd: 'openai/tts-1-hd',
  grok: 'spacexai/grok-tts',
  fish_audio: 'fish-audio/s2.1-pro',
  fish_audio_s1: 'fish-audio/s1',
  fish_audio_s2_pro: 'fish-audio/s2-pro',
  fish_audio_s21_pro_free: 'fish-audio/s2.1-pro-free',
}

export type SpeechGateway = {
  provider: 'openRouter' | 'vercelGateway'
  model: string
  voice: string
  format: 'wav' | 'mp3'
}

function parameters(model: string): [string, SpeechGateway['format']] {
  switch (model) {
    case 'openai/tts-1':
    case 'openai/tts-1-hd':
      return ['alloy', 'mp3']
    case 'spacexai/grok-tts':
    case 'x-ai/grok-voice-tts-1.0':
      return ['eve', 'wav']
    case 'fish-audio/s1':
    case 'fish-audio/s2-pro':
    case 'fish-audio/s2.1-pro':
    case 'fish-audio/s2.1-pro-free':
    case 'fish-audio/s2.1-pro-free:free':
      return ['933563129e564b19a115bedd57b7406a', 'mp3']
    default:
      return ['Kore', 'wav']
  }
}

export function speechGateway(settings: {
  voice_briefing_provider?: unknown
  voice_briefing_tts_model?: unknown
  voice_briefing_tts_custom_model?: unknown
  voice_briefing_tts_voices?: unknown
}): SpeechGateway | null {
  const {
    voice_briefing_provider: provider = 'vercelGateway',
    voice_briefing_tts_model: choice = 'flash',
    voice_briefing_tts_custom_model: custom,
    voice_briefing_tts_voices: voices,
  } = settings
  if (provider !== 'vercelGateway' && provider !== 'openRouter') return null
  if (typeof choice !== 'string') return null
  const key =
    choice === 'custom'
      ? 'custom'
      : Object.hasOwn(speechModelIds, choice)
        ? speechModelIds[choice as keyof typeof speechModelIds]
        : null
  if (!key) return null
  let model = choice === 'custom' ? (typeof custom === 'string' ? custom.trim() : '') : key
  if (!model || /[\r\n]/.test(model)) return null
  if (provider === 'openRouter') {
    if (choice === 'open_ai' || choice === 'open_ai_hd') return null
    if (choice === 'grok') model = 'x-ai/grok-voice-tts-1.0'
    if (choice === 'fish_audio_s21_pro_free') model += ':free'
  }
  const selected =
    voices && typeof voices === 'object' && Object.hasOwn(voices, key)
      ? (voices as Record<string, unknown>)[key]
      : undefined
  const [fallback, format] = parameters(model)
  return {
    provider,
    model,
    voice: (typeof selected === 'string' && selected.trim()) || fallback,
    format: provider === 'openRouter' ? 'mp3' : format,
  }
}

// Local voices still use the configured summary provider for task briefings.
// Boss utterances already contain their spoken text and need no credential.
export type SpeechEngine =
  | SpeechGateway
  | {
      provider: SpeechGateway['provider']
      voice: string
      phonon: Phonon
    }

export function speechEngine(
  settings: VoiceBriefingSettings,
  phonon?: Phonon,
): SpeechEngine | null {
  if (settings.voice_briefing_tts_model !== 'phonon') return speechGateway(settings)
  return phonon
    ? {
        provider: settings.voice_briefing_provider,
        voice: settings.voice_briefing_phonon_voice,
        phonon,
      }
    : null
}

type Post = (url: string, init: RequestInit) => Promise<Response>

// Keep the credential scoped to a single utterance from the originating host.
// Never put it in a store, playback queue, error, or persistent clip metadata.
export async function synthesizeSpeech(
  source: Pick<WakuClient, 'request'>,
  gateway: SpeechEngine,
  parts: readonly string[],
  signal: AbortSignal,
  post: Post = fetch,
) {
  if (signal.aborted || !parts.length) return []
  if ('phonon' in gateway) {
    const audio: ArrayBuffer[] = []
    for (const part of parts) {
      if (signal.aborted) return []
      audio.push(await gateway.phonon(gateway.voice, part, signal))
    }
    return signal.aborted ? [] : audio
  }
  const { provider } = gateway
  const result = await source.request({ type: 'getInferenceCredential', provider })
  if (signal.aborted) return []
  if (result.type !== 'inferenceCredential' || !result.credential?.trim())
    throw new Error('No configured speech credential.')
  return synthesizeWithCredential(result.credential, gateway, parts, signal, post)
}

async function synthesizeWithCredential(
  credential: string,
  gateway: SpeechGateway,
  parts: readonly string[],
  signal: AbortSignal,
  post: Post,
) {
  const { provider, model, voice, format } = gateway
  const vercel = provider === 'vercelGateway'
  const url = vercel
    ? 'https://ai-gateway.vercel.sh/v4/ai/speech-model'
    : 'https://openrouter.ai/api/v1/audio/speech'
  const headers: Record<string, string> = {
    authorization: 'Bearer ' + credential,
    'content-type': 'application/json',
  }
  if (vercel) {
    headers['ai-gateway-protocol-version'] = '0.0.1'
    headers['ai-speech-model-specification-version'] = '4'
    headers['ai-model-id'] = model
  }
  const clips: ArrayBuffer[] = []
  for (const text of parts) {
    if (signal.aborted) return []
    const controller = new AbortController()
    const abort = () => controller.abort()
    signal.addEventListener('abort', abort)
    const timeout = setTimeout(abort, 30_000)
    try {
      const response = await post(url, {
        method: 'POST',
        headers,
        redirect: 'error',
        signal: controller.signal,
        body: JSON.stringify(
          vercel
            ? { text, voice, outputFormat: format }
            : { model, input: text, voice, response_format: 'mp3' },
        ),
      })
      if (!response.ok) throw new Error('Speech synthesis failed.')
      if (vercel) {
        const payload: unknown = await response.json()
        if (
          !payload ||
          typeof payload !== 'object' ||
          !('audio' in payload) ||
          typeof payload.audio !== 'string' ||
          !payload.audio.trim()
        )
          throw new Error('Missing speech audio.')
        const binary = atob(payload.audio)
        clips.push(Uint8Array.from(binary, (char) => char.charCodeAt(0)).buffer)
      } else {
        const bytes = await response.arrayBuffer()
        if (!bytes.byteLength) throw new Error('Missing speech audio.')
        clips.push(bytes)
      }
      if (controller.signal.aborted) throw new Error('Speech synthesis timed out.')
    } catch {
      if (signal.aborted) return []
      throw new Error('Speech synthesis failed.')
    } finally {
      clearTimeout(timeout)
      signal.removeEventListener('abort', abort)
    }
  }
  return clips
}

// The summary and speech calls share one credential from the desktop daemon.
// The reply is never included in a request to the speech endpoint.
export async function generateBriefing(
  source: Pick<WakuClient, 'request'>,
  gateway: SpeechEngine,
  model: string,
  instructions: string,
  reply: string,
  signal: AbortSignal,
  post: Post = fetch,
) {
  if (signal.aborted || !model.trim() || !reply) return null
  const { provider } = gateway
  const result = await source.request({ type: 'getInferenceCredential', provider })
  if (signal.aborted) return null
  if (result.type !== 'inferenceCredential' || !result.credential?.trim()) return null
  const transcript = await requestSummary(
    result.credential,
    provider,
    model,
    instructions,
    reply,
    signal,
    post,
  )
  if (!transcript || signal.aborted) return null
  if ('phonon' in gateway) {
    const audio = await gateway.phonon(gateway.voice, transcript, signal)
    return signal.aborted ? null : { transcript, audio }
  }
  const [audio] = await synthesizeWithCredential(
    result.credential,
    gateway,
    [transcript],
    signal,
    post,
  )
  return audio ? { transcript, audio } : null
}

export async function summarizeBriefing(
  source: Pick<WakuClient, 'request'>,
  provider: SpeechGateway['provider'],
  model: string,
  instructions: string,
  reply: string,
  signal: AbortSignal,
  post: Post = fetch,
) {
  if (signal.aborted || !model.trim() || !reply) return null
  const result = await source.request({ type: 'getInferenceCredential', provider })
  if (signal.aborted || result.type !== 'inferenceCredential' || !result.credential?.trim())
    return null
  return requestSummary(result.credential, provider, model, instructions, reply, signal, post)
}

async function requestSummary(
  credential: string,
  provider: SpeechGateway['provider'],
  model: string,
  instructions: string,
  reply: string,
  signal: AbortSignal,
  post: Post,
) {
  const vercel = provider === 'vercelGateway'
  const headers: Record<string, string> = {
    authorization: 'Bearer ' + credential,
    'content-type': 'application/json',
  }
  if (vercel) headers['ai-gateway-protocol-version'] = '0.0.1'
  const controller = new AbortController()
  const abort = () => controller.abort()
  signal.addEventListener('abort', abort)
  const timeout = setTimeout(abort, 30000)
  let transcript: string
  try {
    const response = await post(
      vercel
        ? 'https://ai-gateway.vercel.sh/v1/chat/completions'
        : 'https://openrouter.ai/api/v1/chat/completions',
      {
        method: 'POST',
        headers,
        redirect: 'error',
        signal: controller.signal,
        body: JSON.stringify({
          model: model.trim(),
          messages: [
            { role: 'system', content: instructions },
            { role: 'user', content: reply },
          ],
        }),
      },
    )
    if (!response.ok) return null
    const payload = (await response.json()) as { choices?: { message?: { content?: unknown } }[] }
    const text = payload?.choices?.[0]?.message?.content
    if (controller.signal.aborted || typeof text !== 'string' || !text.trim()) return null
    transcript = text.trim().split(/\s+/).slice(0, 110).join(' ')
  } finally {
    clearTimeout(timeout)
    signal.removeEventListener('abort', abort)
  }
  return transcript
}

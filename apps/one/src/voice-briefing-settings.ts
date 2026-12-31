import { speechModelIds, type SpeechGateway } from './speech-gateway'

export const summaryModels = {
  'google/gemini-3.8-flash': 'Gemini 3.8 Flash',
  'google/gemini-3.7-flash': 'Gemini 3.7 Flash',
  'google/gemini-3.5-flash-lite': 'Gemini 3.5 Flash-Lite',
  'google/gemini-3.1-flash-lite': 'Gemini 3.1 Flash-Lite',
  'google/gemini-3-flash': 'Gemini 3 Flash',
  'google/gemini-2.5-flash-lite': 'Gemini 2.5 Flash-Lite',
  custom: 'Custom model',
}
export const voiceModels = {
  flash: 'Gemini 3.8 Flash TTS',
  flash_lite: 'Gemini 3.8 Flash-Lite TTS',
  open_ai: 'OpenAI TTS-1',
  open_ai_hd: 'OpenAI TTS-1 HD',
  grok: 'Grok TTS',
  fish_audio: 'Fish Audio S2.1 Pro',
  fish_audio_s1: 'Fish Audio S1',
  fish_audio_s2_pro: 'Fish Audio S2 Pro',
  fish_audio_s21_pro_free: 'Fish Audio S2.1 Pro Free',
  phonon: 'Phonon (local)',
  custom: 'Custom model',
}
export const phononVoices = {
  default: 'Default',
  LMDIYE0Oa377Qh6Z: 'Easton (US)',
  NbpkqMVS3CJeq2j8: 'Zoey (US)',
  X6NceqF285Gr04gb: 'Alfie (UK)',
  '6PWnV0Nq4wu7RVBT': 'Maeve (UK)',
}
export const defaultInstructions =
  "Summarize the agent's latest turn into a single, plain-spoken sentence under 20 words that states only the current status. Do not include questions, details, next steps, suggestions, or greetings. Write exclusively in plain text suitable for TTS, with no punctuation except a final period. Output only the sentence."

type Provider = SpeechGateway['provider']
type VoiceModel = keyof typeof voiceModels
export function supportedVoiceModels(provider: Provider) {
  return (Object.keys(voiceModels) as VoiceModel[]).filter(
    (model) => provider !== 'openRouter' || (model !== 'open_ai' && model !== 'open_ai_hd'),
  )
}
export function voiceKey(model: VoiceModel) {
  return model === 'custom' || model === 'phonon' ? model : speechModelIds[model]
}
function text(value: unknown) {
  return typeof value === 'string' ? value : ''
}
function record(value: unknown): Record<string, unknown> {
  return value && typeof value === 'object' && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : {}
}
function minute(n: unknown) {
  return typeof n === 'number' && Number.isInteger(n) && n >= 0 && n <= 1440
}
export function voiceBriefingSettings(raw: unknown = {}) {
  const settings = record(raw)
  const provider: Provider =
    settings.voice_briefing_provider === 'openRouter' ? 'openRouter' : 'vercelGateway'
  const requested = settings.voice_briefing_tts_model
  const model = supportedVoiceModels(provider).find(
    (value) => value === requested || (value === 'phonon' && requested === 'piper'),
  )
  const voices: Record<string, string> = {}
  const saved = record(settings.voice_briefing_tts_voices)
  for (const key of [...Object.values(speechModelIds), 'custom']) {
    const value = text(saved[key]).trim()
    if (value) voices[key] = value
  }
  const summary =
    text(settings.voice_briefing_summary_model).trim() ||
    (settings.voice_briefing_summary_custom === true ? '' : 'google/gemini-3-flash')
  const voice = text(settings.voice_briefing_phonon_voice)
  const instructions = text(settings.voice_briefing_summary_instructions)
  const sleep = record(settings.voice_briefing_sleep_window)
  const volume = settings.voice_briefing_volume
  return {
    voice_briefing_enabled: settings.voice_briefing_enabled === true,
    voice_briefing_provider: provider as Provider,
    voice_briefing_summary_model: summary,
    voice_briefing_summary_custom:
      settings.voice_briefing_summary_custom === true ||
      !Object.hasOwn(summaryModels, summary) ||
      summary === 'custom',
    voice_briefing_tts_model: model ?? 'flash',
    voice_briefing_tts_custom_model: text(settings.voice_briefing_tts_custom_model),
    voice_briefing_tts_voices: voices,
    voice_briefing_phonon_voice: Object.hasOwn(phononVoices, voice) ? voice : 'default',
    voice_briefing_summary_instructions:
      settings.voice_briefing_summary_instructions_full_prompt === true
        ? instructions
        : defaultInstructions + (instructions.trim() ? '\n\n' + instructions.trim() : ''),
    voice_briefing_summary_instructions_full_prompt: true,
    voice_briefing_autoplay: settings.voice_briefing_autoplay === true,
    voice_briefing_eager: settings.voice_briefing_eager !== false,
    voice_briefing_volume:
      typeof volume === 'number' && Number.isFinite(volume) ? Math.min(2, Math.max(0, volume)) : 1,
    voice_briefing_sleep_window:
      minute(sleep.start_minute) && minute(sleep.end_minute)
        ? { start_minute: Number(sleep.start_minute), end_minute: Number(sleep.end_minute) }
        : null,
    voice_briefing_gate_enabled: settings.voice_briefing_gate_enabled === true,
    voice_briefing_gate_instructions: text(settings.voice_briefing_gate_instructions),
  }
}
export type VoiceBriefingSettings = ReturnType<typeof voiceBriefingSettings>
export function voicePreferenceKey(owner: string) {
  return 'goddard.one.voice.v1.' + owner
}
export function restoreVoiceBriefing(
  owner: string,
  imported: VoiceBriefingSettings,
  storage: Pick<Storage, 'getItem'>,
) {
  try {
    const value = storage.getItem(voicePreferenceKey(owner))
    if (value) return voiceBriefingSettings({ ...imported, ...record(JSON.parse(value)) })
  } catch {}
  return imported
}

export function updateVoice(settings: VoiceBriefingSettings, value: string) {
  const voices = { ...settings.voice_briefing_tts_voices }
  const key = voiceKey(settings.voice_briefing_tts_model)
  if (value.trim()) voices[key] = value.trim()
  else delete voices[key]
  return { ...settings, voice_briefing_tts_voices: voices }
}
export function changeVoiceProvider(settings: VoiceBriefingSettings, provider: Provider) {
  const current = settings.voice_briefing_tts_model
  return {
    ...settings,
    voice_briefing_provider: provider,
    voice_briefing_tts_model: supportedVoiceModels(provider).includes(current)
      ? current
      : ('flash' as const),
  }
}
export function sleepMinute(value: number) {
  return Math.min(1440, Math.max(0, Math.round(value / 15) * 15))
}
export function sleepTime(value: number) {
  const minutes = sleepMinute(value)
  return (
    String(Math.floor(minutes / 60)).padStart(2, '0') + ':' + String(minutes % 60).padStart(2, '0')
  )
}

export function sleepKey(minute: number, key: string) {
  switch (key) {
    case 'ArrowRight':
    case 'ArrowUp':
      return sleepMinute(minute + 15)
    case 'ArrowLeft':
    case 'ArrowDown':
      return sleepMinute(minute - 15)
    case 'Home':
      return 0
    case 'End':
      return 1440
    default:
      return undefined
  }
}

import { expect, test } from 'bun:test'
import { speechGateway } from './speech-gateway'
import {
  changeVoiceProvider,
  defaultInstructions,
  restoreVoiceBriefing,
  sleepKey,
  sleepMinute,
  sleepTime,
  supportedVoiceModels,
  updateVoice,
  voiceBriefingSettings,
  voicePreferenceKey,
} from './voice-briefing-settings'

test('voice defaults are opt-in, and importing legacy text never imports credentials', () => {
  const defaults = voiceBriefingSettings()
  expect(defaults.voice_briefing_enabled).toBeFalse()
  expect(defaults.voice_briefing_autoplay).toBeFalse()
  expect(defaults.voice_briefing_eager).toBeTrue()
  const imported = voiceBriefingSettings({
    voice_briefing_enabled: true,
    voice_briefing_summary_instructions: '  emphasize risks  ',
    voice_briefing_gateway_key: 'ignored',
    voice_briefing_tts_model: 'piper',
    voice_briefing_volume: 0.5,
  })
  expect(imported.voice_briefing_summary_instructions).toBe(
    defaultInstructions + '\n\nemphasize risks',
  )
  expect(imported.voice_briefing_tts_model).toBe('phonon')
  expect(imported.voice_briefing_phonon_voice).toBe('default')
  expect(speechGateway(imported)).toBeNull()
  expect(imported).not.toHaveProperty('voice_briefing_gateway_key')
  expect(voiceBriefingSettings(imported)).toEqual(imported)
})
test('provider changes retain canonical voices and only replace incompatible model choices', () => {
  const vercel = updateVoice(
    voiceBriefingSettings({ voice_briefing_tts_model: 'open_ai_hd' }),
    '  narrator  ',
  )
  expect(speechGateway(vercel)?.voice).toBe('narrator')
  const router = changeVoiceProvider(vercel, 'openRouter')
  expect(supportedVoiceModels('openRouter')).not.toContain('open_ai')
  expect(router.voice_briefing_tts_model).toBe('flash')
  const grok = updateVoice({ ...router, voice_briefing_tts_model: 'grok' }, 'speaker 2')
  const back = changeVoiceProvider(grok, 'vercelGateway')
  expect(speechGateway(back)?.voice).toBe('speaker 2')
  expect(back.voice_briefing_tts_voices['openai/tts-1-hd']).toBe('narrator')
  expect(speechGateway(updateVoice(back, ' '))?.voice).toBe('eve')
  expect(grok.voice_briefing_tts_voices['spacexai/grok-tts']).toBe('speaker 2')
})
test('profile restore preserves an empty custom summary, full prompt, sleep window and opt-out', () => {
  const imported = voiceBriefingSettings({ voice_briefing_enabled: true })
  const edited = voiceBriefingSettings({
    voice_briefing_summary_custom: true,
    voice_briefing_summary_model: '',
    voice_briefing_summary_instructions_full_prompt: true,
    voice_briefing_summary_instructions: '',
    voice_briefing_sleep_window: { start_minute: 1320, end_minute: 420 },
  })
  const storage = {
    getItem: (key: string) => (key === voicePreferenceKey('a') ? JSON.stringify(edited) : null),
  }
  expect(edited.voice_briefing_summary_model).toBe('')
  expect(restoreVoiceBriefing('a', imported, storage)).toEqual(edited)
  expect(restoreVoiceBriefing('b', imported, storage)).toEqual(imported)
  expect(restoreVoiceBriefing('a', imported, { getItem: () => '{' })).toEqual(imported)
})
test('sleep endpoints snap independently in quarter hours including equal and midnight endpoints', () => {
  expect(sleepMinute(1328)).toBe(1335)
  expect(sleepTime(1320)).toBe('22:00')
  expect(sleepTime(420)).toBe('07:00')
  expect(sleepTime(1439)).toBe('24:00')
  expect(sleepKey(0, 'ArrowLeft')).toBe(0)
  expect(sleepKey(420, 'ArrowUp')).toBe(435)
  expect(sleepKey(1320, 'End')).toBe(1440)
  expect(sleepKey(1320, 'Home')).toBe(0)
  expect(sleepKey(420, 'Enter')).toBeUndefined()
  const equal = { start_minute: 420, end_minute: 420 }
  expect(
    voiceBriefingSettings({ voice_briefing_sleep_window: equal }).voice_briefing_sleep_window,
  ).toEqual(equal)
})

import { expect, test } from 'bun:test'
import type { Command } from '@waku/client'
import { generateBriefing, speechGateway, synthesizeSpeech } from './speech-gateway'

const source = {
  request: async (command: Command) => {
    expect(command.type).toBe('getInferenceCredential')
    return { type: 'inferenceCredential', credential: 'fixture' } as const
  },
}
test('speech preferences honor provider catalogs, canonical voice keys and local-only choices', () => {
  expect(speechGateway({})).toEqual({
    provider: 'vercelGateway',
    model: 'google/gemini-3.8-flash-tts',
    voice: 'Kore',
    format: 'wav',
  })
  const router = { voice_briefing_provider: 'openRouter' }
  for (const model of [
    'open_ai',
    'open_ai_hd',
    'piper',
    'phonon',
    'custom',
    'unknown',
    'constructor',
  ])
    expect(speechGateway({ ...router, voice_briefing_tts_model: model })).toBeNull()
  expect(
    speechGateway({
      ...router,
      voice_briefing_tts_model: 'grok',
      voice_briefing_tts_voices: { 'spacexai/grok-tts': ' narrator ' },
    }),
  ).toMatchObject({ model: 'x-ai/grok-voice-tts-1.0', voice: 'narrator', format: 'mp3' })
  expect(
    speechGateway({ ...router, voice_briefing_tts_model: 'fish_audio_s21_pro_free' })?.model,
  ).toBe('fish-audio/s2.1-pro-free:free')
  expect(
    speechGateway({
      voice_briefing_tts_model: 'custom',
      voice_briefing_tts_custom_model: ' openai/tts-1 ',
      voice_briefing_tts_voices: { custom: ' ' },
    }),
  ).toMatchObject({ model: 'openai/tts-1', voice: 'alloy', format: 'mp3' })
})

test('Vercel uses versioned headers and decodes audio for each part in order', async () => {
  const parts: string[] = []
  const clips = await synthesizeSpeech(
    source,
    speechGateway({})!,
    ['a', 'b'],
    new AbortController().signal,
    async (url, init) => {
      expect(url).toBe('https://ai-gateway.vercel.sh/v4/ai/speech-model')
      expect(init.redirect).toBe('error')
      expect(init.headers).toMatchObject({
        'ai-gateway-protocol-version': '0.0.1',
        'ai-speech-model-specification-version': '4',
        'ai-model-id': 'google/gemini-3.8-flash-tts',
        authorization: 'Bearer fixture',
      })
      const body = JSON.parse(String(init.body))
      expect(body).toMatchObject({ voice: 'Kore', outputFormat: 'wav' })
      parts.push(body.text)
      return Response.json({ audio: btoa(body.text) })
    },
  )
  expect(parts).toEqual(['a', 'b'])
  expect(clips.map((bytes) => new Uint8Array(bytes)[0])).toEqual([97, 98])
})

test('OpenRouter receives the source credential and delivers raw MP3 bytes', async () => {
  const gateway = speechGateway({
    voice_briefing_provider: 'openRouter',
    voice_briefing_tts_model: 'grok',
  })!
  const clips = await synthesizeSpeech(
    {
      request: async (command) => {
        expect(command).toEqual({ type: 'getInferenceCredential', provider: 'openRouter' })
        return { type: 'inferenceCredential', credential: 'router-fixture' }
      },
    },
    gateway,
    ['hello'],
    new AbortController().signal,
    async (url, init) => {
      expect(url).toBe('https://openrouter.ai/api/v1/audio/speech')
      expect(init.headers).toEqual({
        authorization: 'Bearer router-fixture',
        'content-type': 'application/json',
      })
      expect(JSON.parse(String(init.body))).toEqual({
        input: 'hello',
        voice: 'eve',
        response_format: 'mp3',
        model: gateway.model,
      })
      return new Response(new Uint8Array([255, 0]))
    },
  )
  expect(new Uint8Array(clips[0]!)).toEqual(new Uint8Array([255, 0]))
})

test('cancel while waiting for a host never posts text, and failure drops partial audio', async () => {
  const controller = new AbortController()
  const gateway = speechGateway({})!
  let sent = 0
  const post = async () =>
    ++sent === 1
      ? Response.json({ audio: 'YQ==' })
      : new Response('private failure', { status: 500 })
  const pending = synthesizeSpeech(source, gateway, ['a'], controller.signal, post)
  controller.abort()
  expect(await pending).toEqual([])
  expect(sent).toBe(0)
  await expect(
    synthesizeSpeech(source, gateway, ['a', 'b', 'c'], new AbortController().signal, post),
  ).rejects.toThrow('Speech synthesis failed.')
  expect(sent).toBe(2)
})

test('manual briefing uses the selected provider for summary and voices only the capped answer', async () => {
  for (const provider of ['openRouter', 'vercelGateway'] as const) {
    const calls: string[] = []
    const words = Array.from({ length: 114 }, (_, i) => 'word' + i)
    const result = await generateBriefing(
      source,
      speechGateway({ voice_briefing_provider: provider })!,
      ' summary-model ',
      'instructions',
      'original reply',
      new AbortController().signal,
      async (url, init) => {
        calls.push(url)
        const body = JSON.parse(String(init.body))
        expect(init.redirect).toBe('error')
        if (calls.length === 1) {
          expect(body).toEqual({
            model: 'summary-model',
            messages: [
              { role: 'system', content: 'instructions' },
              { role: 'user', content: 'original reply' },
            ],
          })
          return Response.json({ choices: [{ message: { content: words.join(' \n ') } }] })
        }
        expect(body.input ?? body.text).toBe(words.slice(0, 110).join(' '))
        return provider === 'openRouter' ? new Response('A') : Response.json({ audio: 'QQ==' })
      },
    )
    expect(calls).toEqual(
      provider === 'openRouter'
        ? [
            'https://openrouter.ai/api/v1/chat/completions',
            'https://openrouter.ai/api/v1/audio/speech',
          ]
        : [
            'https://ai-gateway.vercel.sh/v1/chat/completions',
            'https://ai-gateway.vercel.sh/v4/ai/speech-model',
          ],
    )
    expect(result?.audio.byteLength).toBe(1)
  }
})
test('an aborted or empty summary cannot start a speech request', async () => {
  for (const cancel of [true, false]) {
    const controller = new AbortController()
    let sent = 0
    const result = await generateBriefing(
      source,
      speechGateway({})!,
      'model',
      'instructions',
      'reply',
      controller.signal,
      async () => {
        sent++
        if (cancel) controller.abort()
        return Response.json({ choices: [{ message: { content: cancel ? 'late' : '   ' } }] })
      },
    )
    expect(sent).toBe(1)
    expect(result).toBeNull()
  }
})

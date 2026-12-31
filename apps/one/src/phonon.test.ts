import { expect, test } from 'bun:test'
import { createPhonon, phononAssets } from './phonon'
import { generateBriefing, speechEngine, synthesizeSpeech } from './speech-gateway'
import { voiceBriefingSettings } from './voice-briefing-settings'

const easton = 'LMDIYE0Oa377Qh6Z'
const settings = voiceBriefingSettings({
  voice_briefing_tts_model: 'phonon',
  voice_briefing_phonon_voice: easton,
})
const signal = new AbortController().signal
const wav = new ArrayBuffer(46)
new DataView(wav).setUint32(0, 0x52494646)
new DataView(wav).setUint32(8, 0x57415645)

test('only catalog voices extend the pinned local model', () => {
  const base = phononAssets('default')
  expect(base.assets.map((a) => a.bytes)).toEqual([4634, 64512352, 277967, 256136])
  expect(base.voice).toBe('default-voice.safetensors')
  for (const id of ['constructor', '../outside', '']) expect(phononAssets(id)).toEqual(base)
  const selected = phononAssets(easton)
  expect(selected.voice).toBe('voices/' + easton + '.safetensors')
  expect(selected.assets.slice(0, 4)).toEqual(base.assets)
  expect(selected.assets[4]?.url).toEndWith('/' + selected.voice)
})

test('queued cancellation skips installation and invalid output releases the next job', async () => {
  const calls: string[] = []
  const local = createPhonon({
    async ensure(file) {
      calls.push(file)
    },
    async synthesize(voice, text) {
      calls.push(voice, text)
      return text === 'bad' ? new ArrayBuffer(46) : wav
    },
  })
  const controller = new AbortController()
  const bad = local('default', 'bad', signal)
  const cancelled = local(easton, 'cancelled', controller.signal)
  const next = local(easton, 'next', signal)
  controller.abort()
  await expect(bad).rejects.toThrow('output')
  await expect(cancelled).rejects.toThrow('cancelled')
  expect(await next).toBe(wav)
  for (const text of [' ', 'é'.repeat(32769)])
    await expect(local(easton, text, signal)).rejects.toThrow('input')
  expect(calls).toEqual([
    ...phononAssets('default').assets.map((a) => a.file),
    'default-voice.safetensors',
    'bad',
    ...phononAssets(easton).assets.map((a) => a.file),
    phononAssets(easton).voice,
    'next',
  ])
})

test('Phonon sends only the summary request to the configured provider', async () => {
  const calls: string[] = []
  const engine = speechEngine(settings, async (id, text) => {
    calls.push(id, text)
    return wav
  })!
  const result = await generateBriefing(
    { request: async () => ({ type: 'inferenceCredential', credential: 'fixture' }) as const },
    engine,
    'model',
    'instructions',
    'original reply',
    signal,
    async (url) => {
      calls.push(url)
      return Response.json({ choices: [{ message: { content: 'summary' } }] })
    },
  )
  expect(result).toEqual({ transcript: 'summary', audio: wav })
  expect(calls).toEqual(['https://ai-gateway.vercel.sh/v1/chat/completions', easton, 'summary'])
})

test('previously summarized parts need no credentials and local failures never retry online', async () => {
  const calls: string[] = []
  const engine = speechEngine(settings, async (_, text) => {
    calls.push(text)
    if (text === 'bad') throw new Error('local failure')
    return wav
  })!
  const unexpected = async (): Promise<never> => {
    calls.push('network')
    throw new Error('unexpected request')
  }
  expect(
    await synthesizeSpeech(
      { request: unexpected },
      engine,
      ['first', 'second'],
      signal,
      unexpected,
    ),
  ).toEqual([wav, wav])
  await expect(
    synthesizeSpeech({ request: unexpected }, engine, ['bad'], signal, unexpected),
  ).rejects.toThrow('local failure')
  expect(calls).toEqual(['first', 'second', 'bad'])
  expect(speechEngine(settings)).toBeNull()
})

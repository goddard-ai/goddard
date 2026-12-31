import { expect, test } from 'bun:test'
import type { Command, WakuClient } from '@waku/client'
import { resolveBossSpeech, speechDirectory, type SpeechStorage } from './speech-library'
import { speechGateway } from './speech-gateway'

const signal = new AbortController().signal
const bytes = (text: string) => new TextEncoder().encode(text).buffer as ArrayBuffer
const decode = (data: ArrayBuffer) => new TextDecoder().decode(data)
function clip(text: string, expiresAt?: number) {
  const id = crypto.randomUUID()
  return { text, id, file: id + '.wav', expiresAt }
}
function fixture(clips: ReturnType<typeof clip>[] = []) {
  const files = new Map(clips.map((c) => [c.file, bytes(c.text)]))
  let index = JSON.stringify({ clips })
  const storage: SpeechStorage = {
    index: () => index,
    save: (text) => {
      index = text
    },
    read: (file) => files.get(file) ?? null,
    create: (file, audio) => {
      files.set(file, audio)
    },
    remove: (file) => {
      files.delete(file)
    },
  }
  const calls: Command[] = []
  let answers: Record<string, unknown> = {}
  const source = {
    request: async (command: Command) => {
      calls.push(command)
      if (command.type === 'getSettings')
        return {
          type: 'settings',
          settings: {
            eval: { provider: 'typeSafe' },
            inference: {
              typeSafe: { credentialConfigured: true },
              vercelGateway: { credentialConfigured: true },
              openRouter: { credentialConfigured: true },
            },
          },
        }
      if (command.type === 'evaluate') return { type: 'evaluation', evaluation: { answers } }
      if (command.type === 'getInferenceCredential')
        return { type: 'inferenceCredential', credential: 'fixture' }
      throw Error(command.type)
    },
  } as unknown as WakuClient
  const generated: string[] = []
  const engine = {
    provider: 'vercelGateway' as const,
    voice: 'default',
    phonon: async (_: string, text: string) => {
      generated.push(text)
      return bytes(text)
    },
  }
  return {
    storage,
    files,
    source,
    engine,
    calls,
    generated,
    clips: () => JSON.parse(index).clips as ReturnType<typeof clip>[],
    answer: (next: Record<string, unknown>) => {
      answers = next
    },
    speak: async (...parts: string[]) =>
      (await resolveBossSpeech(storage, source, engine, parts, signal)).map(decode),
  }
}

test('local legacy clips are case and whitespace insensitive, renew expiry and need no daemon', async () => {
  const saved = clip('HÉLLO world')
  const f = fixture([saved])
  const now = Math.floor(Date.now() / 1000)
  expect(await f.speak('  héllo\n WORLD ')).toEqual([saved.text])
  expect(f.calls).toEqual([])
  expect(f.generated).toEqual([])
  expect(f.clips()[0]!.expiresAt).toBeGreaterThanOrEqual(now + 30 * 86400)
  f.files.clear()
  expect(await f.speak(saved.text)).toEqual([saved.text])
  expect(f.clips()).toHaveLength(1)
  expect(f.clips()[0]!.file).not.toBe(saved.file)
  expect(f.generated).toEqual([saved.text])
})

test('one Jev batch ranks 16 candidates, gates each choice and preserves multipart order', async () => {
  const f = fixture([
    clip('shared words'),
    ...Array.from({ length: 20 }, (_, i) => clip('candidate ' + i)),
  ])
  function pick(choice: string, confidence = 0.5, p = 0.7) {
    return { type: 'choice', choice, confidence, probabilities: { [choice]: p } }
  }
  f.answer({
    'part-0': pick('shared words'),
    'part-2': pick('candidate 19', 0.49),
    'part-3': pick('candidate 19', 0.9, 0.69),
    'part-4': pick('candidate 0'),
    'part-5': pick('synthesize a new clip'),
  })
  expect(
    await f.speak('two shared words', 'CANDIDATE 1', 'second', 'third', 'fourth', 'fifth'),
  ).toEqual(['shared words', 'candidate 1', 'second', 'third', 'fourth', 'fifth'])
  expect(f.generated).toEqual(['second', 'third', 'fourth', 'fifth'])
  expect(f.calls.map((c) => c.type)).toEqual(['getSettings', 'evaluate'])
  const command = f.calls[1]!
  if (command.type !== 'evaluate') throw Error()
  expect(command.feature).toBe('boss-speech')
  expect(command.questions['part-1']).toBeUndefined()
  const options = Object.keys(command.questions['part-0']!.criteria!)
  expect(options).toHaveLength(17)
  expect(options.slice(0, 3)).toEqual(['shared words', 'candidate 19', 'candidate 18'])
  expect(options.at(-1)).toBe('synthesize a new clip')
})

test('overlapping jobs merge at commit and failed writes leave the prior library intact', async () => {
  const f = fixture()
  await Promise.all([f.speak('a'), f.speak('b')])
  expect(
    f
      .clips()
      .map((c) => c.text)
      .sort(),
  ).toEqual(['a', 'b'])
  f.storage.save = () => {
    throw Error('cannot save')
  }
  expect(await f.speak('c')).toEqual(['c'])
  expect(f.files.size).toBe(2)
  expect(f.clips()).toHaveLength(2)
})

test('only over 256 clips do expired and then least recently used clips leave disk', async () => {
  const now = Math.floor(Date.now() / 1000)
  const entries = Array.from({ length: 256 }, (_, i) => clip(String(i), i ? now + i + 100 : 0))
  const f = fixture(entries)
  await f.speak('1')
  expect(f.files.has(entries[0]!.file)).toBeTrue()
  await f.speak('new')
  expect(f.files.has(entries[0]!.file)).toBeFalse()
  await f.speak('another')
  expect(f.files.has(entries[1]!.file)).toBeTrue()
  expect(f.files.has(entries[2]!.file)).toBeFalse()
  expect(f.clips()).toHaveLength(256)
})

test('invalid paths bypass storage and cannot authorize reads, removal or replacement', async () => {
  const f = fixture([{ ...clip('abc'), file: '../outside.wav' }])
  expect(await f.speak('abc')).toEqual(['abc'])
  expect(f.generated).toEqual(['abc'])
  expect(f.clips()[0]?.file).toBe('../outside.wav')
  expect(f.files.size).toBe(1)
})

test('cancellation after synthesis and evaluation errors never publish partial audio', async () => {
  const f = fixture([clip('existing')])
  f.source.request = async () => {
    throw Error('offline')
  }
  expect(await f.speak('other')).toEqual(['other'])
  const controller = new AbortController()
  f.engine.phonon = async () => {
    controller.abort()
    return bytes('cancel')
  }
  expect(
    await resolveBossSpeech(
      f.storage,
      f.source,
      f.engine,
      ['existing', 'cancel'],
      controller.signal,
    ),
  ).toEqual([])
  expect(f.clips()).toHaveLength(2)
})

test('hosted reuse checks source settings without fetching credentials or paying for synthesis', async () => {
  const f = fixture([clip('abc')])
  const engine = speechGateway({})!
  const post = async () => {
    throw Error('unexpected post')
  }
  expect(
    (await resolveBossSpeech(f.storage, f.source, engine, ['ABC'], signal, post)).map(decode),
  ).toEqual(['abc'])
  expect(f.calls.map((c) => c.type)).toEqual(['getSettings'])
  f.source.request = async () => {
    throw Error('offline')
  }
  expect(await resolveBossSpeech(f.storage, f.source, engine, ['ABC'], signal, post)).toEqual([])
})

test('local GPUI paths stay compatible, remote caches and Phonon voices stay separate', async () => {
  const f = fixture()
  expect(await speechDirectory(speechGateway({})!, null)).toBe('speech')
  expect(await speechDirectory(f.engine, null)).toBe('speech/phonon/default')
  expect(await speechDirectory({ ...f.engine, voice: '../bad' }, null)).toBe(
    'speech/phonon/default',
  )
  expect(await speechDirectory({ ...f.engine, voice: 'LMDIYE0Oa377Qh6Z' }, null)).toBe(
    'speech/phonon/LMDIYE0Oa377Qh6Z',
  )
  const remote = await speechDirectory(f.engine, '../remote')
  expect(remote).toMatch(/^speech\/hosts\/[a-f0-9]{64}\/phonon\/default$/)
  expect(remote).not.toBe(await speechDirectory(f.engine, 'other'))
})

test('hosted multipart speech generates only misses and saves audio in the provider format', async () => {
  const f = fixture([clip('start'), clip('end')])
  const engine = speechGateway({ voice_briefing_provider: 'openRouter' })!
  const posted: string[] = []
  const result = await resolveBossSpeech(
    f.storage,
    f.source,
    engine,
    ['START', 'middle', 'END'],
    signal,
    async (_url, init) => {
      posted.push(JSON.parse(String(init.body)).input)
      return new Response(bytes('generated'))
    },
  )
  expect(result.map(decode)).toEqual(['start', 'generated', 'end'])
  expect(posted).toEqual(['middle'])
  expect(f.clips().at(-1)?.file).toEndWith('.mp3')
  expect(f.calls.map((c) => c.type)).toEqual(['getSettings', 'evaluate', 'getInferenceCredential'])
})

test('future schemas stay intact and failed multipart generation writes nothing', async () => {
  const f = fixture()
  f.storage.index = () => JSON.stringify({ version: 2, clips: [] })
  expect(await f.speak('first')).toEqual(['first'])
  expect(f.files.size).toBe(0)
  f.storage.index = () => null
  f.engine.phonon = async (_, text) => {
    if (text === 'second') throw Error('cancelled')
    return bytes(text)
  }
  await expect(f.speak('first', 'second')).rejects.toThrow('cancelled')
  expect(f.files.size).toBe(0)
})

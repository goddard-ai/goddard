import { expect, test } from 'bun:test'
import type { Command, ResponsePayload } from '@waku/client'
import { createComposerDictation } from './composer-dictation'
import { dictationSamples } from './dictation-wave'

const ready = { type: 'whistleStatus', available: true, downloaded: true } as const
const heard = (text: string): ResponsePayload => ({
  type: 'transcription',
  text,
  words: [],
  language: 'en',
})

function fixture(
  request: (command: Command) => Promise<ResponsePayload>,
  samples = new Int16Array([1]),
  authorize = async () => true,
) {
  const events: string[] = []
  const dictation = createComposerDictation({
    authorize,
    start(uid) {
      events.push(uid ? 'start:' + uid : 'start')
      return {
        finish() {
          events.push('stop')
          return samples
        },
        cancel() {
          events.push('cancel')
        },
      }
    },
  })
  dictation.connect({ connected: true, request }, 'en')
  function bind(id: string) {
    return dictation.bind(id, (text) => {
      events.push(id + ':' + text)
      return true
    })
  }
  return { ...dictation, events, bind, bindRemote: dictation.bind, leave: bind('a') }
}

test('long dictation publishes once, only after every clip succeeds on retry', async () => {
  const clip = 16_000 * 28
  const pcm = new Int16Array(clip + 2)
  pcm.set([-32768, 32767], clip)
  const lengths: number[] = []
  const d = fixture(async (command) => {
    if (command.type === 'getWhistleStatus') return ready
    if (command.type !== 'transcribe') throw Error(command.type)
    lengths.push(command.pcm.length)
    if (command.pcm.length === clip) return heard('  hello ')
    expect(command.pcm).toEqual([-32768, 32767])
    if (lengths.length === 2) throw Error('interrupted')
    return heard(' world\n')
  }, pcm)
  await d.toggle()
  await d.toggle()
  expect(d.state.error).toContain('retry')
  expect(d.events).toEqual(['start', 'stop'])
  await d.toggle()
  expect(lengths).toEqual([clip, 2, clip, 2])
  expect(d.events).toEqual(['start', 'stop', 'a:hello world'])
  expect(d.state.phase).toBe('idle')
})

test('navigation stops recording and only the original composer can retry', async () => {
  const d = fixture(async (command) => (command.type === 'transcribe' ? heard('saved') : ready))
  await d.toggle()
  d.leave()
  const back = d.bind('b')
  await d.toggle()
  expect(d.state.error).toContain('original chat')
  expect(d.events).toEqual(['start', 'stop'])
  back()
  d.bind('a')
  await d.toggle()
  expect(d.events.at(-1)).toBe('a:saved')
})

test('a late transcript cannot insert into another visit even after returning', async () => {
  const response = Promise.withResolvers<ResponsePayload>()
  const d = fixture(async (command) => (command.type === 'transcribe' ? response.promise : ready))
  await d.toggle()
  const pending = d.toggle()
  d.leave()
  d.bind('a')
  response.resolve(heard('saved'))
  await pending
  expect(d.events).toEqual(['start', 'stop'])
  await d.toggle()
  expect(d.events.at(-1)).toBe('a:saved')
})

test('prepare the missing model once and never record after leaving the permission prompt', async () => {
  const permission = Promise.withResolvers<boolean>()
  const waiting = Promise.withResolvers<void>()
  const commands: string[] = []
  const d = fixture(
    async (command) => {
      commands.push(command.type)
      return { ...ready, downloaded: command.type === 'downloadWhistleModel' }
    },
    undefined,
    () => {
      waiting.resolve()
      return permission.promise
    },
  )
  const pending = d.toggle()
  await d.toggle()
  await waiting.promise
  d.leave()
  permission.resolve(true)
  await pending
  expect(commands).toEqual(['getWhistleStatus', 'downloadWhistleModel'])
  expect(d.events).toEqual([])
})

test('unavailable model and denied microphone do not start recording', async () => {
  const unavailable = fixture(async () => ({ ...ready, available: false }))
  await unavailable.toggle()
  expect(unavailable.state.error).toContain('unavailable')
  const denied = fixture(
    async () => ready,
    undefined,
    async () => false,
  )
  await denied.toggle()
  expect(denied.state.error).toContain('Microphone')
  expect([...unavailable.events, ...denied.events]).toEqual([])
})

test('disabling dictation discards active audio and silence starts a new take', async () => {
  const d = fixture(async (command) => (command.type === 'transcribe' ? heard('  ') : ready))
  await d.toggle()
  await d.toggle()
  expect(d.state.error).toContain('No speech')
  await d.toggle()
  d.reset()
  expect(d.events).toEqual(['start', 'stop', 'start', 'cancel'])
})

test('only complete mono 16 kHz PCM is passed to Whistle, skipping padded WAV metadata', () => {
  const file = new ArrayBuffer(58)
  const header = new DataView(file)
  const tag = (at: number, text: string) =>
    new Uint8Array(file, at, text.length).set(new TextEncoder().encode(text))
  tag(0, 'RIFF')
  header.setUint32(4, 50, true)
  tag(8, 'WAVEfmt ')
  header.setUint32(16, 16, true)
  header.setUint16(20, 1, true)
  header.setUint16(22, 1, true)
  header.setUint32(24, 16000, true)
  header.setUint16(34, 16, true)
  tag(36, 'JUNK')
  header.setUint32(40, 1, true)
  tag(46, 'data')
  header.setUint32(50, 4, true)
  header.setInt16(54, -1, true)
  header.setInt16(56, 127, true)
  expect([...dictationSamples(file)]).toEqual([-1, 127])
  expect(dictationSamples(file.slice(0, 57))).toHaveLength(0)
  header.setUint32(24, 48000, true)
  expect(dictationSamples(file)).toHaveLength(0)
})

test('a failed model download can retry without asking for microphone permission', async () => {
  let downloads = 0
  const d = fixture(
    async (command) => {
      if (command.type !== 'downloadWhistleModel') throw Error(command.type)
      if (!downloads++) throw Error('offline')
      return ready
    },
    undefined,
    async () => {
      throw Error('unexpected permission request')
    },
  )
  expect(await d.download()).toBe(false)
  expect(d.state.downloadError).toContain('offline')
  expect(d.state.downloading).toBe(false)
  expect(await d.download()).toBe(true)
  expect(d.state.downloaded).toBe(true)
  expect(d.state.downloadError).toBe('')
  expect(d.events).toEqual([])
})

test('replacing the desktop daemon invalidates pending model and transcription replies', async () => {
  const reply = Promise.withResolvers<ResponsePayload>()
  const d = fixture(async (command) =>
    command.type === 'getWhistleStatus' ? ready : reply.promise,
  )
  await d.toggle()
  const pending = d.toggle()
  d.connect(null, 'en')
  reply.resolve(heard('old response'))
  await pending
  expect(d.state.phase).toBe('idle')
  expect(d.events).toEqual(['start', 'stop'])
  const model = Promise.withResolvers<ResponsePayload>()
  d.connect({ connected: true, request: () => model.promise }, 'en')
  const download = d.download()
  d.connect(null, 'en')
  model.resolve(ready)
  expect(await download).toBe(false)
  expect(d.state.downloaded).toBe(false)
})

test('remote recordings stay local and retry only on the original host identity', async () => {
  const commands: string[] = []
  const d = fixture(async (command) => {
    commands.push(command.type)
    return command.type === 'transcribe' ? heard('done') : ready
  })
  d.leave()
  const original = {}
  function remote(identity: object) {
    return d.bindRemote(
      'same',
      (text) => {
        d.events.push(identity === original ? text : 'wrong host')
        return true
      },
      { identity, capture: () => () => true },
    )
  }
  const leave = remote(original)
  await d.toggle()
  const leaveReplacement = remote({})
  leave()
  expect(d.events).toEqual(['start', 'stop'])
  await d.toggle()
  expect(d.state.error).toContain('original chat')
  leaveReplacement()
  const leaveLocal = d.bind('same')
  await d.toggle()
  leaveLocal()
  expect(commands).toEqual(['getWhistleStatus'])
  remote(original)
  await d.toggle()
  expect(commands).toEqual(['getWhistleStatus', 'transcribe'])
  expect(d.events).toEqual(['start', 'stop', 'done'])
})

test('a stale remote visit cannot start the microphone or insert a late clip before unmount', async () => {
  let revision = 0
  const visit = {
    identity: {},
    capture() {
      const initial = revision
      return () => initial === revision
    },
  }
  const response = Promise.withResolvers<ResponsePayload>()
  let requests = 0
  const d = fixture(
    async (command) => {
      if (command.type !== 'transcribe') return ready
      requests++
      return response.promise
    },
    new Int16Array(16_000 * 28 + 1),
  )
  d.leave()
  d.bindRemote(
    'remote draft',
    (text) => {
      d.events.push(text)
      return true
    },
    visit,
  )
  const preparing = d.toggle()
  revision++
  await preparing
  expect(d.events).toEqual([])
  await d.toggle()
  const finishing = d.toggle()
  revision++
  response.resolve(heard('partial'))
  await finishing
  expect(requests).toBe(1)
  expect(d.state.error).toContain('original chat')
  expect(d.events).toEqual(['start', 'stop'])
  await d.toggle()
  expect(d.events).toEqual(['start', 'stop', 'partial partial'])
})

test('stop releases capture even before a desktop disconnect reaches the UI', async () => {
  const d = fixture(async () => ready)
  const desktop = { connected: true, request: async () => ready }
  d.connect(desktop, 'en')
  await d.toggle()
  desktop.connected = false
  await d.toggle()
  expect(d.events).toEqual(['start', 'stop'])
  expect(d.state.phase).toBe('error')
})

test('changing the pinned input stops capture and applies the new device on next start', async () => {
  const d = fixture(async () => ready)
  d.setInputDevice('usb')
  await d.toggle()
  d.setInputDevice('usb')
  expect(d.state.phase).toBe('recording')
  d.setInputDevice('')
  expect(d.state.phase).toBe('idle')
  await d.toggle()
  expect(d.events).toEqual(['start:usb', 'cancel', 'start'])
  d.reset()
})

test('switching devices while requesting permission invalidates the pending start', async () => {
  const permission = Promise.withResolvers<boolean>()
  const waiting = Promise.withResolvers<void>()
  const d = fixture(async () => ready, undefined, () => {
    waiting.resolve()
    return permission.promise
  })
  const pending = d.toggle()
  await waiting.promise
  d.setInputDevice('usb')
  permission.resolve(true)
  await pending
  expect(d.state.phase).toBe('idle')
  expect(d.events).toEqual([])
})

test('an unavailable pinned microphone never retries with the default device', async () => {
  const attempts: string[] = []
  const d = createComposerDictation({
    authorize: async () => true,
    start(uid) {
      attempts.push(uid)
      throw new Error('Microphone unavailable')
    },
  })
  d.connect({ connected: true, request: async () => ready }, 'en')
  d.bind('a', () => true)
  d.setInputDevice('usb')
  await d.toggle()
  expect(d.state.phase).toBe('error')
  await d.toggle()
  expect(attempts).toEqual(['usb', 'usb'])
})

import { expect, test } from 'bun:test'
import type { TranscriptRow } from './transcript-rows'
import { briefingReply, briefingTail, manualBriefing } from './manual-briefing'
import { voiceBriefingSettings } from './voice-briefing-settings'

const settings = voiceBriefingSettings({ voice_briefing_enabled: true, voice_briefing_volume: 0.7 })
const reply = { id: 'message', text: 'reply' }
const clip = { audio: new ArrayBuffer(4), transcript: 'summary' }
function fixture() {
  const log: string[] = []
  const requests: Array<{ signal: AbortSignal; complete(value: typeof clip | null): void }> = []
  const ends: (() => void)[] = []
  const controller = manualBriefing({
    client: {
      connected: true,
      request: async () => {
        throw Error('unexpected RPC')
      },
    },
    generate: async (_client, _gateway, _model, _instructions, text, signal) =>
      new Promise((resolve) => {
        log.push(text)
        requests.push({ signal, complete: resolve })
      }),
    error: (key) => log.push(key),
    play(_audio, volume, done) {
      log.push('play ' + volume)
      ends.push(done)
      return {
        pause: () => log.push('pause'),
        resume: () => log.push('resume'),
        stop: () => log.push('stop'),
        remaining: () => 63.75,
      }
    },
  })
  controller.configure(settings, 'task')
  return { controller, log, requests, ends }
}
test('brief only visible settled assistant text, counting Unicode scalars at the input boundary', () => {
  const row: TranscriptRow = {
    kind: 'message',
    key: 'm',
    partial: false,
    message: {
      id: 'm',
      role: 'assistant',
      turn_id: null,
      streaming: false,
      created_at: 0,
      content: 'internal',
      display_content: 'public reply',
    },
  }
  expect(briefingReply(row)).toEqual({ id: 'm', text: 'public reply' })
  expect(briefingReply({ ...row, partial: true })).toBeNull()
  for (const change of [{ streaming: true }, { hidden: true }, { role: 'user' as const }])
    expect(briefingReply({ ...row, message: { ...row.message, ...change } })).toBeNull()
  const tail = '𐐀' + 'x'.repeat(23999)
  expect(briefingTail('prefix' + tail)).toBe(tail)
})
test('palette and footer cancel the same job and stale completions cannot consume a retry', async () => {
  const { controller: c, log, requests } = fixture()
  c.select(reply)
  const pending = c.requestLatest(reply.id)
  expect(c.state.pending[c.keyFor(reply.id)]).toBeTrue()
  await c.request(reply)
  expect(requests[0]!.signal.aborted).toBeTrue()
  const retry = c.request(reply)
  requests[0]!.complete(clip)
  await pending
  expect(c.state.pending[c.keyFor(reply.id)]).toBeTrue()
  requests[1]!.complete(clip)
  await retry
  expect(log).toEqual(['reply', 'reply', 'play 0.7'])
  expect(c.state.generated[c.keyFor(reply.id)]).toBeTrue()
  c.reset()
})
test('manual replay reuses audio across task visits and playback owns only one transport', async () => {
  const { controller: c, log, requests, ends } = fixture()
  const pending = c.request(reply)
  requests[0]!.complete(clip)
  await pending
  expect(c.transport.remaining).toBe(63)
  c.toggle()
  expect(c.transport.paused).toBeTrue()
  c.toggle()
  c.restart()
  ends[0]!()
  expect(c.transport.active).toBeTrue()
  c.configure(settings, 'another')
  expect(c.transport.active).toBeFalse()
  expect(c.state.generated[c.keyFor(reply.id)]).toBeUndefined()
  c.stop()
  c.configure(settings, 'task')
  await c.request(reply)
  expect(log).toEqual([
    'reply',
    'play 0.7',
    'pause',
    'resume',
    'stop',
    'play 0.7',
    'stop',
    'play 0.7',
  ])
  ends.at(-1)!()
  expect(c.transport.active).toBeFalse()
  c.reset()
})
test('navigation, voice changes and opt-out discard pending audio', async () => {
  for (const [next, session] of [
    [settings, 'another'],
    [{ ...settings, voice_briefing_tts_model: 'grok' }, 'task'],
    [{ ...settings, voice_briefing_enabled: false }, 'task'],
  ] as const) {
    const { controller: c, log, requests } = fixture()
    const pending = c.request(reply)
    c.configure(next, session)
    expect(requests[0]!.signal.aborted).toBeTrue()
    requests[0]!.complete(clip)
    await pending
    expect(log).toEqual(['reply'])
    c.reset()
  }
})
test('an unavailable Phonon adapter never falls back to a hosted voice and a disabled experiment does no work', async () => {
  const { controller: c, log } = fixture()
  c.configure({ ...settings, voice_briefing_tts_model: 'phonon' }, 'task')
  await c.request(reply)
  c.configure({ ...settings, voice_briefing_enabled: false }, 'task')
  await c.request(reply)
  expect(log).toEqual(['errors.voice_briefing'])
})

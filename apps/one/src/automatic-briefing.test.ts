import { expect, test } from 'bun:test'
import type { AgentSession, Command, WakuClient } from '@waku/client'
import { automaticBriefings, quietHours } from './automatic-briefing'
import { manualBriefing } from './manual-briefing'
import { voiceBriefingSettings } from './voice-briefing-settings'

const turn = 'turn'
const text = 'a'.repeat(300)
const settings = voiceBriefingSettings({
  voice_briefing_enabled: true,
  voice_briefing_autoplay: true,
})
const flush = () => new Promise((resolve) => setTimeout(resolve, 0))
function fixture(
  overrides: Partial<typeof settings> = {},
  speech?: {
    deferBriefing(run: () => void, signal: AbortSignal): boolean
    playback(active: boolean): void
  },
) {
  const log: string[] = []
  let now = new Date(2026, 1, 1, 18)
  let truncated = false
  let score = 1
  let configured = true
  let session = task('idle', 'initial')
  let delay: Promise<void> | undefined
  const config = { ...settings, ...overrides }
  function task(status: string, id: string, content = text) {
    return {
      id: 'session',
      provider: 'codex',
      status,
      history_generation: 0,
      transcript_blocks: [],
      messages: [{ id, turn_id: turn, role: 'assistant', content, streaming: false }],
      turns: [],
    } as unknown as AgentSession
  }
  function client(name: string) {
    return {
      connected: true,
      transcriptWindowsAvailable: false,
      request: async (command: Command, id?: string) => {
        switch (command.type) {
          case 'readTranscriptWindow': {
            log.push(name + ' window')
            const message = session.messages[0]!
            return {
              type: 'transcriptWindow',
              window: {
                sessionId: session.id,
                sessionHeader: session,
                entryCount: 1,
                messageCount: 1,
                messageBase: 0,
                turns: [],
                queuedMessages: [],
                entries: [
                  {
                    seq: 0,
                    afterMessage: 0,
                    turnId: turn,
                    data: {
                      kind: 'message',
                      message,
                      payloads: truncated
                        ? [{ field: 'content', bytes: 4000, truncated: true }]
                        : [],
                    },
                  },
                ],
              },
            }
          }
          case 'hydrateSession':
            log.push(name + ' read')
            return { type: 'session', session }
          case 'getSettings':
            return {
              type: 'settings',
              settings: {
                eval: { provider: 'typeSafe' },
                inference: {
                  typeSafe: { credentialConfigured: true },
                  vercelGateway: { credentialConfigured: configured },
                },
              },
            }
          case 'evaluate':
            expect(id).toBe('session')
            expect(command.feature).toBe('voice-briefing-gate')
            expect(command.questions.brief).toMatchObject({
              type: 'noul',
              instructions: expect.stringContaining('priority'),
            })
            log.push(name + ' gate')
            return {
              type: 'evaluation',
              evaluation: { answers: { brief: { type: 'noul', noul: score } } },
            }
          default:
            throw Error(command.type)
        }
      },
    } as unknown as WakuClient
  }
  const desktop = client('desktop'),
    remote = client('remote')
  const player = manualBriefing({
    ...speech,
    client: desktop,
    phonon: async (voice, summary) => {
      log.push('phonon ' + voice + ' ' + summary)
      return new ArrayBuffer(2)
    },
    error: (key) => log.push(key),
    play: () => {
      log.push('play')
      return {
        pause: () => log.push('pause'),
        resume: () => log.push('resume'),
        stop: () => log.push('stop'),
        remaining: () => 10,
      }
    },
  })
  const auto = automaticBriefings({
    desktop,
    player,
    clock: () => now,
    summarize: async (source, _provider, _model, _prompt, reply) => {
      expect(source === desktop).toBeTrue()
      log.push('summary ' + reply[0])
      if (delay) await delay
      return 'summary'
    },
    voice:
      config.voice_briefing_tts_model === 'phonon'
        ? undefined
        : async (source, _gateway, parts) => {
            expect(source === desktop).toBeTrue()
            expect(parts).toEqual(['summary'])
            log.push('voice')
            return [new ArrayBuffer(2)]
          },
  })
  auto.configure(config)
  function visit(host: WakuClient | null, focused = true) {
    player.configure(config, host ? 'scope' : '')
    auto.visit(host, host ? 'session' : undefined, 0, focused)
  }
  function complete(host: WakuClient, id: string, content = text) {
    auto.observe(host, [task('working', id)])
    session = task('idle', id, content)
    auto.observe(host, [session])
  }
  auto.observe(desktop, [session])
  auto.observe(remote, [session])
  return {
    auto,
    player,
    desktop,
    remote,
    log,
    visit,
    complete,
    windowed(partial: boolean) {
      truncated = partial
      Object.assign(remote, { transcriptWindowsAvailable: true })
    },
    setScore: (next: number) => (score = next),
    setReady: (next: boolean) => (configured = next),
    hour(value: number) {
      now = new Date(2026, 1, 1, value)
      auto.refresh()
    },
    stall(value: Promise<void>) {
      delay = value
    },
    close() {
      auto.reset()
      player.reset()
    },
  }
}

test('only away completions qualify, including a selected but unfocused session', async () => {
  const f = fixture({ voice_briefing_eager: false })
  f.visit(f.desktop)
  f.complete(f.desktop, 'visible')
  f.visit(f.desktop, false)
  f.complete(f.desktop, 'away')
  await flush()
  expect(f.log).toEqual(['desktop read'])
  f.visit(f.desktop)
  await flush()
  expect(f.log).toEqual(['desktop read', 'summary a', 'voice', 'play'])
  f.visit(f.desktop, false)
  f.visit(f.desktop)
  await flush()
  expect(f.log.at(-1)).toBe('stop')
  f.close()
})
test('eager work prepares one audio clip per absence and plays only the newest eligible reply', async () => {
  const f = fixture()
  f.complete(f.remote, 'first')
  await flush()
  f.complete(f.remote, 'second', 'b'.repeat(300))
  await flush()
  f.complete(f.remote, 'short', '𐐀'.repeat(299))
  await flush()
  expect(f.log).toEqual([
    'remote read',
    'summary a',
    'voice',
    'remote read',
    'summary b',
    'remote read',
  ])
  f.visit(f.desktop)
  await flush()
  expect(f.log).not.toContain('play')
  f.visit(f.remote)
  await flush()
  expect(f.log.slice(-2)).toEqual(['voice', 'play'])
  expect(f.player.state.generated[f.player.keyFor('second')]).toBeTrue()
  f.close()
})
test('session Jev gate rejects a routine reply and allows the threshold, desktop owns synthesis', async () => {
  const f = fixture({
    voice_briefing_gate_enabled: true,
    voice_briefing_gate_instructions: 'priority',
  })
  f.setScore(0.49)
  f.complete(f.remote, 'routine')
  await flush()
  expect(f.log).toEqual(['remote read', 'remote gate'])
  f.setScore(0.5)
  f.complete(f.remote, 'important')
  await flush()
  f.visit(f.remote)
  await flush()
  expect(f.log.slice(-5)).toEqual(['remote read', 'remote gate', 'summary a', 'voice', 'play'])
  f.close()
})
test('quiet hours hold audio, pause at entry, resume on exit and yield to explicit playback', async () => {
  const window = { start_minute: 1320, end_minute: 420 }
  const f = fixture({ voice_briefing_sleep_window: window })
  f.hour(22)
  f.complete(f.desktop, 'quiet')
  f.visit(f.desktop)
  await flush()
  expect(f.log).toEqual(['desktop read', 'summary a', 'voice'])
  f.hour(7)
  f.hour(23)
  f.hour(8)
  expect(f.log.slice(-3)).toEqual(['play', 'pause', 'resume'])
  f.player.toggle()
  f.hour(23)
  f.hour(9)
  expect(f.log.at(-1)).toBe('pause')
  f.close()
  expect(
    quietHours(
      { ...settings, voice_briefing_sleep_window: { start_minute: 50, end_minute: 50 } },
      new Date(),
    ),
  ).toBeFalse()
})
test('late eager work cannot play after disconnect, departure, opt-out or explicit cancellation', async () => {
  for (const reason of ['disconnect', 'leave', 'disable', 'cancel']) {
    const f = fixture()
    const delay = Promise.withResolvers<void>()
    f.stall(delay.promise)
    f.complete(f.remote, 'pending')
    f.visit(f.remote)
    await flush()
    expect(f.player.state.pending[f.player.keyFor('pending')]).toBeTrue()
    if (reason === 'disconnect') f.auto.disconnect(f.remote)
    if (reason === 'leave') f.visit(null)
    if (reason === 'disable') f.auto.configure({ ...settings, voice_briefing_autoplay: false })
    if (reason === 'cancel') await f.player.request({ id: 'pending', text })
    delay.resolve()
    await flush()
    expect(f.log).toEqual(['remote read', 'summary a'])
    expect(Object.keys(f.player.state.pending)).toEqual([])
    f.close()
  }
})
test('disabled autoplay and absent credentials never spend on a briefing', async () => {
  const f = fixture({ voice_briefing_autoplay: false })
  f.complete(f.remote, 'off')
  await flush()
  expect(f.log).toEqual([])
  f.auto.configure(settings)
  f.setReady(false)
  f.complete(f.remote, 'missing')
  await flush()
  expect(f.log).toEqual(['remote read'])
  f.close()
})

test('skipping a quiet-hours clip removes the waiting transport and prevents wake playback', async () => {
  const f = fixture({ voice_briefing_sleep_window: { start_minute: 1320, end_minute: 420 } })
  f.hour(23)
  f.complete(f.desktop, 'waiting')
  f.visit(f.desktop)
  await flush()
  expect(f.player.transport.waiting).toBeTrue()
  f.player.skip()
  expect(f.player.transport.waiting).toBeFalse()
  f.hour(9)
  expect(f.log).not.toContain('play')
  f.close()
})
test('history replacements and tasks without a playback surface do not trigger speculative reads', async () => {
  const f = fixture()
  for (const props of [
    { incognito: true },
    { boss_managed: true },
    { friend_peer_id: 'friend' },
    { archived_at: 12 },
  ]) {
    const task = { id: 'session', ...props }
    f.auto.observe(f.desktop, [{ ...task, status: 'working' } as AgentSession])
    f.auto.observe(f.desktop, [{ ...task, status: 'idle' } as AgentSession])
  }
  f.auto.observe(f.desktop, [
    { id: 'session', status: 'working', history_generation: 1 } as AgentSession,
  ])
  f.auto.observe(f.desktop, [
    { id: 'session', status: 'idle', history_generation: 2 } as AgentSession,
  ])
  await flush()
  expect(f.log).toEqual([])
  f.close()
})
test('a newer settled response supersedes an in-flight eager summary', async () => {
  const f = fixture()
  const delay = Promise.withResolvers<void>()
  f.stall(delay.promise)
  f.complete(f.remote, 'older')
  await flush()
  f.complete(f.remote, 'new', 'b'.repeat(300))
  await flush()
  f.visit(f.remote)
  delay.resolve()
  await flush()
  expect(f.log).toEqual(['remote read', 'summary a', 'remote read', 'summary b', 'voice', 'play'])
  f.close()
})

test('bounded remote transcript reads reject partial payloads before hosted work', async () => {
  const f = fixture()
  f.windowed(true)
  f.complete(f.remote, 'incomplete')
  await flush()
  expect(f.log).toEqual(['remote window'])
  f.windowed(false)
  f.complete(f.remote, 'whole')
  f.visit(f.remote)
  await flush()
  expect(f.log).toEqual(['remote window', 'remote window', 'summary a', 'voice', 'play'])
  f.close()
})

test('remote autoplay speaks the desktop summary with the selected local voice', async () => {
  const f = fixture({
    voice_briefing_tts_model: 'phonon',
    voice_briefing_phonon_voice: 'LMDIYE0Oa377Qh6Z',
    voice_briefing_eager: false,
  })
  f.complete(f.remote, 'away')
  await flush()
  f.visit(f.remote)
  await flush()
  expect(f.log).toEqual(['remote read', 'summary a', 'phonon LMDIYE0Oa377Qh6Z summary', 'play'])
  f.close()
})

test('a ready automatic briefing waits for Boss speech, then rechecks the active task', async () => {
  for (const leave of [true, false]) {
    let talking = true
    let resume: (() => void) | undefined
    let signal: AbortSignal | undefined
    const activity: boolean[] = []
    const f = fixture(
      { voice_briefing_eager: false },
      {
        deferBriefing(run, owner) {
          if (!talking) return false
          resume = run
          signal = owner
          return true
        },
        playback: (active) => activity.push(active),
      },
    )
    f.complete(f.remote, 'waiting')
    await flush()
    f.visit(f.remote)
    await flush()
    expect(f.log.at(-1)).toBe('voice')
    expect(signal?.aborted).toBeFalse()
    if (leave) f.visit(null)
    expect(signal?.aborted).toBe(leave)
    talking = false
    resume!()
    expect(f.log.includes('play')).toBe(!leave)
    if (!leave) {
      expect(activity.at(-1)).toBeTrue()
      f.player.skip()
      expect(activity.at(-1)).toBeFalse()
    }
    f.close()
  }
})

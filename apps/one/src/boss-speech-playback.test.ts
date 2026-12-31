import { expect, test } from 'bun:test'
import { bossSpeechPlayback, type BossTransport } from './boss-speech-playback'
import { speechGateway } from './speech-gateway'

function fixture() {
  const source = () => ({
    connected: true,
    request: async () => {
      throw Error('unexpected RPC')
    },
  })
  const local = source(),
    remote = source()
  let enabled = true
  let transport: BossTransport<typeof local> | null = null
  const log: string[] = []
  const requests: Array<{ signal: AbortSignal; complete: () => void }> = []
  const ends: Array<() => void> = []
  const player = bossSpeechPlayback<typeof local>({
    transport: (next) => {
      transport = next
    },
    microphone: () => 'granted',
    authorize: async () => true,
    listen: () => () => {},
    offer: () => () => {},
    open: () => {},
    expire: () => () => {},
    gateway: () => (enabled ? speechGateway({}) : null),
    resolve: (host, _gateway, parts, signal) =>
      new Promise((resolve) => {
        log.push(host === local ? 'local' : 'remote')
        requests.push({
          signal,
          complete: () => resolve(parts.map((part) => new TextEncoder().encode(part).buffer)),
        })
      }),
    play(bytes, done) {
      ends.push(done)
      log.push(new TextDecoder().decode(bytes))
      return {
        pause: () => log.push('pause'),
        resume: () => log.push('resume'),
        stop: () => log.push('stop'),
      }
    },
  })
  const send = (host: typeof local, parts: string[], active = false) =>
    player.receive(host, { requestId: parts[0]!, parts }, active)
  return {
    player,
    send,
    log,
    local,
    remote,
    ends,
    requests,
    transport: () => transport,
    disable() {
      enabled = false
      player.reset()
    },
  }
}

test('consent resolves on the originating host and transports serialize entire utterances', async () => {
  const f = fixture()
  f.send(f.local, ['one', 'two'])
  f.send(f.remote, ['three'])
  expect(f.log).toEqual([])
  f.player.enter(f.local)
  f.player.enter(f.remote)
  expect(f.log).toEqual(['local', 'remote'])
  f.requests[0]!.complete()
  f.requests[1]!.complete()
  await Promise.resolve()
  f.player.toggle(f.local)
  f.player.toggle(f.local)
  f.player.toggle(f.remote)
  f.ends[0]!()
  f.ends[1]!()
  f.ends[2]!()
  expect(f.log).toEqual(['local', 'remote', 'one', 'pause', 'resume', 'two', 'three'])
  f.player.toggle(f.remote)
  expect(f.log.at(-1)).toBe('three')
})

test('disconnect cancels one host and suppresses late completion while another continues', async () => {
  const f = fixture()
  f.send(f.local, ['first', 'second'], true)
  f.send(f.remote, ['third'], true)
  f.requests[0]!.complete()
  f.requests[1]!.complete()
  await Promise.resolve()
  f.send(f.local, ['stale'], true)
  f.player.disconnect(f.local)
  expect(f.requests[2]!.signal.aborted).toBe(true)
  f.requests[2]!.complete()
  f.ends[0]!()
  await Promise.resolve()
  expect(f.log).toEqual(['local', 'remote', 'first', 'local', 'stop', 'third'])
  f.disable()
  f.player.toggle(f.remote)
  f.send(f.remote, ['new'], true)
  expect(f.log.at(-1)).toBe('stop')
})

test('sidebar transport follows the last speaking daemon and drops stale actions', async () => {
  const f = fixture()
  f.send(f.remote, ['remote clip'], true)
  expect(f.transport()).toBeNull()
  f.requests[0]!.complete()
  await Promise.resolve()
  const first = f.transport()!
  expect(first.host).toBe(f.remote)
  expect(first.action).toBe('pause')
  first.toggle()
  expect(f.transport()?.action).toBe('resume')
  f.transport()!.toggle()
  f.ends[0]!()
  expect(f.transport()?.action).toBe('replay')
  f.transport()!.toggle()
  expect(f.transport()?.action).toBe('pause')
  f.send(f.local, ['local clip'], true)
  first.toggle()
  expect(f.log.at(-1)).toBe('local')
  expect(f.transport()).toBeNull()
  f.requests[1]!.complete()
  await Promise.resolve()
  expect(f.transport()?.host).toBe(f.local)
  f.ends[1]!()
  expect(f.transport()?.action).toBe('pause')
  f.disable()
  expect(f.transport()).toBeNull()
  expect(f.log.at(-1)).toBe('stop')
})

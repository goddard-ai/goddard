import { expect, test } from 'bun:test'
import { speechConsent } from './speech-consent'
function fixture(access: 'granted' | 'denied' | 'undetermined' = 'granted') {
  const log: string[] = []
  const heard: Array<(event: 'heard' | 'ended') => void> = []
  const expires: Array<() => void> = []
  const offers: Array<() => void> = []
  const permission = Promise.withResolvers<boolean>()
  const gate = speechConsent<string>({
    microphone: () => access,
    authorize: () => {
      log.push('ask')
      return permission.promise
    },
    listen(listener) {
      heard.push(listener)
      return () => log.push('stop')
    },
    offer(accept, ms) {
      expect(ms).toBe(10000)
      offers.push(accept)
      return () => log.push('hide')
    },
    expire(callback, ms) {
      expect(ms).toBe(60000)
      expires.push(callback)
      return () => {}
    },
    open: (host) => log.push('open ' + host),
    dispatch: (host, request) => log.push(host + ':' + request.requestId),
  })
  const send = (host: string, id: string, inChat = false) =>
    gate.receive(host, { requestId: id, parts: [id] }, inChat)
  return { gate, send, log, heard, expires, offers, permission }
}

test('entering a Boss chat consents only for its host even after listening expires', () => {
  const f = fixture()
  f.send('local', 'a')
  f.send('remote', 'b')
  f.expires.at(-1)!()
  f.heard.at(-1)!('heard')
  f.gate.enter('remote')
  expect(f.log).toEqual(['stop', 'stop', 'remote:b'])
  f.offers[0]!()
  expect(f.log.slice(-3)).toEqual(['hide', 'open local', 'local:a'])
})
test('spoken consent leaves navigation alone and ignores superseded recognition callbacks', () => {
  const f = fixture()
  f.send('a', '1')
  f.send('b', '2')
  f.heard[0]!('heard')
  f.expires[0]!()
  for (let i = 0; i < 3; i++) f.heard.at(-1)!('ended')
  expect(f.heard.length).toBe(5)
  f.heard.at(-1)!('heard')
  expect(f.log.slice(-3)).toEqual(['hide', 'a:1', 'b:2'])
  f.send('c', '3')
  f.offers[0]!()
  expect(f.log.at(-1)).toBe('b:2')
})
test('pending speech is bounded and disconnect drops that host without opening its chat', () => {
  const f = fixture()
  for (let i = 0; i < 10; i++) f.send(i === 2 ? 'old' : 'host', String(i))
  f.gate.disconnect('old')
  f.offers[0]!()
  expect(f.log.filter((x) => x.startsWith('host:'))).toEqual([
    'host:3',
    'host:4',
    'host:5',
    'host:6',
    'host:7',
    'host:8',
    'host:9',
  ])
  expect(f.log).toContain('open host')
  expect(f.offers.length).toBe(1)
})
test('permission prompts coalesce and denial releases speech without navigating', async () => {
  const f = fixture('undetermined')
  f.send('a', '1')
  f.send('b', '2')
  f.permission.resolve(false)
  await f.permission.promise
  expect(f.log).toEqual(['ask', 'hide', 'a:1', 'b:2'])
  const stale = fixture('undetermined')
  stale.send('a', '1')
  stale.gate.reset()
  stale.permission.resolve(true)
  await stale.permission.promise
  expect(stale.heard.length).toBe(0)
  expect(stale.log).toEqual(['ask', 'hide'])
})
test('a denied microphone or an already selected Boss bypasses the waiting queue', () => {
  const denied = fixture('denied')
  denied.send('remote', '1')
  expect(denied.log).toEqual(['remote:1'])
  const chat = fixture()
  chat.send('local', '2', true)
  expect(chat.log).toEqual(['local:2'])
  expect(chat.offers).toEqual([])
})

test('exhausted recognition retries leave only explicit consent available', () => {
  const f = fixture()
  f.send('a', '1')
  for (let i = 0; i < 5; i++) f.heard.at(-1)!('ended')
  f.heard.at(-1)!('heard')
  expect(f.heard).toHaveLength(4)
  expect(f.log).not.toContain('a:1')
  f.offers[0]!()
  expect(f.log.at(-1)).toBe('a:1')
})

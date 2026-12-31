import { expect, test } from 'bun:test'
import type { BossSpeechRequest } from '@waku/client'
import { bossSpeechEvents } from './boss-speech'

function host() {
  let listener: (request: BossSpeechRequest) => void
  return {
    connected: true,
    subscribeBossSpeech(callback: typeof listener) {
      listener = callback
      return () => {}
    },
    send(requestId: string) {
      listener({ requestId, parts: ['hello'] })
    },
  }
}

test('only a live source can consume a speech ID across host and session changes', () => {
  const events = bossSpeechEvents()
  const old = host(),
    local = host(),
    remote = host()
  const seen: string[] = []
  let current = false
  const off = events.subscribe(
    old,
    () => true,
    () => seen.push('old'),
  )
  off()
  events.subscribe(
    remote,
    () => current,
    () => seen.push('remote'),
  )
  events.subscribe(
    local,
    () => true,
    () => seen.push('local'),
  )
  old.send('id')
  remote.send('id')
  local.send('id')
  current = true
  remote.send('id')
  local.connected = false
  local.send('second')
  remote.send('second')
  expect(seen).toEqual(['local', 'remote'])
})

test('speech request history retains the latest 64 distinct broadcasts', () => {
  const events = bossSpeechEvents()
  const client = host()
  const ids: string[] = []
  events.subscribe(
    client,
    () => true,
    (_, request) => ids.push(request.requestId),
  )
  for (let n = 0; n < 65; n++) client.send(String(n))
  client.send('1')
  client.send('0')
  expect(ids.slice(64)).toEqual(['64', '0'])
})

import { expect, test } from 'bun:test'
import { parseDaemonConnectLink } from '../../mobile/src/lib/daemon-profile'
import { pairingCode, pairingAddress } from './listener-qr'

test('the desktop payload survives the mobile scanner parser without losing reserved characters', () => {
  const secret = crypto.randomUUID() + '+/&='
  let matched = false
  pairingCode('ws://192.168.1.8:34123', 'Studio & Mac', secret, (payload, level) => {
    const decoded = parseDaemonConnectLink(payload)
    matched =
      decoded.token === secret &&
      decoded.name === 'Studio & Mac' &&
      decoded.address === 'ws://192.168.1.8:34123' &&
      level === 0
    return new Uint8Array(441)
  })
  expect(matched).toBe(true)
})
test('only a single unambiguous LAN address replaces the hostname', () => {
  const pick = (...addresses: string[]) => pairingAddress('studio.local', addresses, '1234')
  expect(pick('127.0.0.1', '::1', '10.0.1.2')).toBe('ws://10.0.1.2:1234')
  expect(pick('192.168.1.1', '172.16.0.1')).toBe('ws://studio.local:1234')
  expect(pick()).toBe('ws://studio.local:1234')
})
test('pairing produces only numeric SVG geometry', () => {
  const result = pairingCode('ws://studio.local:34123', 'Studio', crypto.randomUUID())
  expect(result.size).toBeGreaterThan(21)
  expect(/^[MhvHZ0-9 ]+$/.test(result.path)).toBe(true)
})

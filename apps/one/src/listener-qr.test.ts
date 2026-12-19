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
test('the routed endpoint uses the listener port, ignoring interface and ephemeral source port', () => {
  const pick = (endpoint: string | null) => pairingAddress('studio.local', endpoint, '1234')
  expect(pick('10.0.1.2:50120')).toBe('ws://10.0.1.2:1234')
  expect(pick('192.168.1.9%en0:51111')).toBe('ws://192.168.1.9:1234')
  expect(pick('100.64.2.3:123')).toBe('ws://100.64.2.3:1234')
  for (const invalid of [
    null,
    '127.0.0.1:123',
    '0.0.0.0:0',
    '[::1]:32',
    '333.2.1.4:404',
    '<redacted>',
    '10.0.1.2:3/path',
  ])
    expect(pick(invalid)).toBe('ws://studio.local:1234')
})
test('pairing produces only numeric SVG geometry', () => {
  const result = pairingCode('ws://studio.local:34123', 'Studio', crypto.randomUUID())
  expect(result.size).toBeGreaterThan(21)
  expect(/^[MhvHZ0-9 ]+$/.test(result.path)).toBe(true)
})

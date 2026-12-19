import { expect, test } from 'bun:test'
import { PROTOCOL_VERSION } from '@waku/client'
import { createManagedDaemon, type ManagedDaemonHost } from './managed-daemon'

test('daemon startup accepts a valid readiness line followed by a large stdout chunk', async () => {
  let alive = true
  const host: ManagedDaemonHost = {
    async loadSettings() {
      return { token: 'token', allowedOrigins: [] }
    },
    async spawn({ onStdout }) {
      const ready = JSON.stringify({
        address: '127.0.0.1:1234',
        pid: 42,
        protocolVersion: PROTOCOL_VERSION,
      })
      onStdout(ready + '\n' + 'x'.repeat(20000))
      return {
        pid: 42,
        isAlive: () => alive,
        async terminate() {
          alive = false
        },
      }
    },
  }
  const daemon = createManagedDaemon(host)
  expect((await daemon.start()).address).toBe('127.0.0.1:1234')
  await daemon.stop()
  expect(alive).toBe(false)
})

test('daemon startup rejects an oversized readiness line', async () => {
  let alive = true
  const daemon = createManagedDaemon({
    async loadSettings() {
      return { token: 'token', allowedOrigins: [] }
    },
    async spawn({ onStdout }) {
      onStdout('x'.repeat(16385) + '\n')
      return {
        pid: 42,
        isAlive: () => alive,
        async terminate() {
          alive = false
        },
      }
    },
  })
  await expect(daemon.start()).rejects.toThrow('invalid readiness response')
  await daemon.stop()
  expect(alive).toBe(false)
})

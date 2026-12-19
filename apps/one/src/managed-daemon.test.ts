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

test('a child that exits during spawn is still cleaned up after startup rejects', async () => {
  let alive = true
  let terminated = 0
  const daemon = createManagedDaemon({
    async loadSettings() {
      return { token: 'token', allowedOrigins: [] }
    },
    async spawn({ onExit }) {
      onExit()
      return {
        pid: 42,
        isAlive: () => alive,
        async terminate() {
          terminated++
          alive = false
        },
      }
    },
  })
  await expect(daemon.start()).rejects.toThrow()
  await new Promise((resolve) => setTimeout(resolve, 0))
  expect(terminated).toBe(1)
  await daemon.stop()
})

test('stopping during an in-flight spawn terminates a child returned later', async () => {
  let release!: () => void
  const pending = new Promise<void>((resolve) => {
    release = resolve
  })
  let alive = true
  let entered!: () => void
  const started = new Promise<void>((resolve) => {
    entered = resolve
  })
  const daemon = createManagedDaemon({
    async loadSettings() {
      return { token: 'token', allowedOrigins: [] }
    },
    async spawn() {
      entered()
      await pending
      return {
        pid: 42,
        isAlive: () => alive,
        async terminate() {
          alive = false
        },
      }
    },
  })
  const starting = daemon.start()
  await started
  await daemon.stop()
  await expect(starting).rejects.toThrow('cancelled')
  release()
  await new Promise((resolve) => setTimeout(resolve, 0))
  expect(alive).toBe(false)
})

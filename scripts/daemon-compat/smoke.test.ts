// Black-box contracts shared by the Rust daemon and future Go candidates.
// Run: GODDARD_COMPAT_DAEMON=/absolute/path/to/daemon bun test scripts/daemon-compat/smoke.test.ts
import { afterAll, beforeAll, describe, expect, test } from 'bun:test'
import { mkdtemp, mkdir, rm } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { connect } from 'node:net'
import { spawn, type ChildProcessWithoutNullStreams } from 'node:child_process'
import { createInterface } from 'node:readline'
import { PROTOCOL_VERSION } from '../../packages/waku-client/src/generated/constants'

const executable = process.env.GODDARD_COMPAT_DAEMON
if (!executable) throw new Error('Set GODDARD_COMPAT_DAEMON to the daemon executable')
const token = 'compatibility-test-token'
const clientId = '00000000-0000-4000-8000-000000000001'
let root: string
let child: ChildProcessWithoutNullStreams
let address: string

function launch(home: string) {
  // Never inherit user data paths or credentials; preserve only the executable search path.
  const daemon = spawn(resolve(executable!), ['--bind', '127.0.0.1:0', '--parent-pid', String(process.pid)], {
    env: { HOME: home, GODDARD_DATA_DIR: home, GODDARD_DEV_DATA_DIR: home, GODDARD_DAEMON_TOKEN: token, PATH: process.env.PATH, ...(process.env.SystemRoot ? { SystemRoot: process.env.SystemRoot } : {}) },
    stdio: 'pipe',
  })
  daemon.stderr.resume()
  return daemon
}
function exited(process: ChildProcessWithoutNullStreams): Promise<number | null> {
  if (process.exitCode !== null || process.signalCode !== null) return Promise.resolve(process.exitCode)
  return new Promise((resolve, reject) => { process.once('exit', resolve); process.once('error', reject) })
}
async function firstLine(process: ChildProcessWithoutNullStreams): Promise<string> {
  const lines = createInterface({ input: process.stdout })
  try {
    return await Promise.race([
      (async () => { for await (const line of lines) return line; throw new Error('daemon exited before readiness') })(),
      new Promise<never>((_, reject) => setTimeout(() => reject(new Error('readiness timed out')), 15000).unref()),
    ])
  } finally { lines.close() }
}
async function hello(version: number, credential: string): Promise<any> {
  return new Promise((resolve, reject) => {
    const ws = new WebSocket(`ws://${address}/v1`)
    const timer = setTimeout(() => { ws.close(); reject(new Error('hello timed out')) }, 5000)
    ws.onopen = () => ws.send(JSON.stringify({ type: 'hello', protocolVersion: version, token: credential, clientId }))
    ws.onmessage = event => { clearTimeout(timer); ws.close(); try { resolve(JSON.parse(String(event.data))) } catch (e) { reject(e) } }
    ws.onerror = () => { clearTimeout(timer); reject(new Error('websocket failed')) }
  })
}

async function rawFirstMessage(payload: string): Promise<string> {
  return new Promise((resolve, reject) => {
    const ws = new WebSocket(`ws://${address}/v1`)
    const timer = setTimeout(() => { ws.close(); reject(new Error('first message timed out')) }, 5000)
    ws.onopen = () => ws.send(payload)
    ws.onmessage = event => { clearTimeout(timer); ws.close(); resolve(JSON.parse(String(event.data)).type) }
    ws.onclose = () => { clearTimeout(timer); resolve('closed') }
    ws.onerror = () => { clearTimeout(timer); reject(new Error('websocket failed')) }
  })
}

async function originStatus(origin: string): Promise<string> {
  return new Promise((resolve, reject) => {
    const [host, port] = address.split(':')
    const socket = connect(Number(port), host)
    const timer = setTimeout(() => { socket.destroy(); reject(new Error('HTTP handshake timed out')) }, 5000)
    socket.on('connect', () => socket.write(`GET /v1 HTTP/1.1\r\nHost: ${address}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\nOrigin: ${origin}\r\n\r\n`))
    socket.once('data', data => { clearTimeout(timer); socket.destroy(); resolve(data.toString().split('\r\n')[0]!) })
    socket.once('error', error => { clearTimeout(timer); reject(error) })
  })
}

describe('daemon compatibility smoke contracts', () => {
  beforeAll(async () => {
    root = await mkdtemp(join(tmpdir(), 'goddard-compat-'))
    child = launch(root)
    const ready = JSON.parse(await firstLine(child))
    expect(ready.protocolVersion).toBe(PROTOCOL_VERSION)
    expect(ready.pid).toBe(child.pid)
    expect(ready.address).toMatch(/^127\.0\.0\.1:[1-9][0-9]*$/)
    address = ready.address
  }, 20000)
  afterAll(async () => {
    if (child && child.exitCode === null && child.signalCode === null) { child.kill(); await exited(child) }
    if (root) await rm(root, { recursive: true, force: true })
  })
  test('authenticates a native client', async () => {
    const reply = await hello(PROTOCOL_VERSION, token)
    expect(reply.type).toBe('hello')
    expect(reply.protocolVersion).toBe(PROTOCOL_VERSION)
    expect(typeof reply.daemonVersion).toBe('string')
    expect(reply.taskViewsAvailable).toBe(true)
    expect(reply.transcriptWindowsAvailable).toBe(true)
  })
  test('rejects an incorrect token', async () => {
    expect(await hello(PROTOCOL_VERSION, `${token}-wrong`)).toEqual({ type: 'rejected', message: 'authentication failed' })
  })
  test('rejects incompatible protocol before authentication', async () => {
    const reply = await hello(PROTOCOL_VERSION + 1, 'wrong')
    expect(reply.type).toBe('rejected')
    expect(reply.message).toContain(`client protocol ${PROTOCOL_VERSION + 1} does not match daemon protocol ${PROTOCOL_VERSION}`)
  })
  test('validates first-message JSON before authenticating', async () => {
    const valid = `{"type":"hello","protocolVersion":${PROTOCOL_VERSION},"token":"${token}","clientId":"${clientId}"}`
    expect(await rawFirstMessage(valid)).toBe('hello')
    expect(await rawFirstMessage(valid.replace(clientId, '00000000000040008000000000000001'))).toBe('hello')
    expect(await rawFirstMessage(valid.slice(0, -1) + ',"token":"other"}')).toBe('closed')
    expect(await rawFirstMessage(valid.slice(0, -1) + ',"resumeFrom":null}')).toBe('closed')
    expect(await rawFirstMessage(valid.replace(token, String.raw`\ud800`))).toBe('closed')
    expect(await rawFirstMessage(valid.slice(0, -1) + ',"deviceName":1,"deviceName":2}')).toBe('hello')
  })
  test('answers an undecodable request using its non-nil ID', async () => {
    const ws = new WebSocket(`ws://${address}/v1`)
    const response = await new Promise<any>((resolve, reject) => {
      const timer = setTimeout(() => { ws.close(); reject(new Error('request timed out')) }, 5000)
      let ready = false
      ws.onopen = () => ws.send(JSON.stringify({ type: 'hello', protocolVersion: PROTOCOL_VERSION, token, clientId }))
      ws.onmessage = event => {
        const value = JSON.parse(String(event.data))
        if (!ready) {
          ready = true
          ws.send(JSON.stringify({ type: 'request', requestId: clientId, sessionId: clientId, runtimeId: 'bad', command: { type: 'getSettings' } }))
          return
        }
        clearTimeout(timer); ws.close(); resolve(value)
      }
      ws.onerror = () => { clearTimeout(timer); reject(new Error('websocket failed')) }
    })
    expect(response.type).toBe('response')
    expect(response.requestId).toBe(clientId)
    expect(response.outcome.status).toBe('error')
    expect(response.outcome.error.message).toContain('daemon could not decode request')
  })
  test('rejects unapproved browser origins', async () => {
    expect(await originStatus('https://attacker.example')).toMatch(/^HTTP\/1\.1 403\b/)
  })
  test('does not announce readiness when state cannot load', async () => {
    const badRoot = await mkdtemp(join(tmpdir(), 'goddard-compat-bad-'))
    let bad: ChildProcessWithoutNullStreams | undefined
    try {
      await mkdir(join(badRoot, 'auto-prompts.json'))
      bad = launch(badRoot)
      let output = ''
      bad.stdout.on('data', chunk => { output += chunk })
      const result = await Promise.race([exited(bad), new Promise<never>((_, reject) => setTimeout(() => reject(new Error('failed startup timed out')), 10000).unref())])
      expect(result).not.toBe(0)
      expect(output).toBe('')
    } finally {
      if (bad && bad.exitCode === null && bad.signalCode === null) { bad.kill(); await exited(bad) }
      await rm(badRoot, { recursive: true, force: true })
    }
  }, 15000)
})

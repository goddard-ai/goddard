import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import {
  buildLabel,
  debugBuildRows,
  daemonSections,
  keepAwake,
  listenerRows,
} from './daemon-settings'

test('daemon search filters the available cards and respects external ownership', () => {
  expect(daemonSections('daemon', true)).toEqual({
    hosts: true,
    external: true,
    awake: true,
    commands: true,
  })
  expect(daemonSections('browser origins', false).external).toBe(false)
  expect(daemonSections('SSH', true)).toEqual({
    hosts: true,
    external: false,
    awake: false,
    commands: false,
  })
  expect(listenerRows('browser origins', true, true).origins).toBe(true)
  expect(daemonSections('keep awake', false).awake).toBe(true)
  expect(daemonSections('shell script', false).commands).toBe(true)
})

test('Keep awake reads the latest document before changing just that field', async () => {
  const calls: unknown[] = []
  const client = {
    request: async (command: { type: string }) => {
      calls.push(command)
      return command.type === 'getSettings'
        ? { type: 'settings', settings: { keep_awake: false, qa_branch: 'custom', future: true } }
        : { type: 'ack' }
    },
  } as unknown as WakuClient
  expect(await keepAwake(client, false)).toBe(false)
  expect(await keepAwake(client, true)).toBe(true)
  expect(calls).toEqual([
    { type: 'getSettings' },
    { type: 'getSettings' },
    { type: 'updateSettings', settings: { keep_awake: true, qa_branch: 'custom', future: true } },
  ])
})

test('a retired settings page never writes and a missing acknowledgement is not success', async () => {
  const writes: string[] = []
  const client = {
    request: async ({ type }: { type: string }) => {
      writes.push(type)
      return { type: 'settings', settings: { keep_awake: false } }
    },
  } as unknown as WakuClient
  await expect(keepAwake(client, true, () => false)).rejects.toThrow()
  expect(writes).toEqual(['getSettings'])
  await expect(keepAwake(client, true)).rejects.toThrow('Could not update')
})

test('debug build rows distinguish app and daemon revisions and disappear in release', () => {
  const app = buildLabel('1.2.3', 'abc')
  expect(app).toBe('1.2.3 · abc')
  expect(debugBuildRows('', null, '2.0')).toEqual([])
  expect(debugBuildRows('daemon', app, buildLabel('2.0', null))).toEqual([
    { name: 'Daemon', value: '2.0' },
  ])
  expect(debugBuildRows('build', app, null)[1]?.value).toBe('Disconnected')
  expect(debugBuildRows('unrelated', app, null)).toEqual([])
})

test('listener search counts only rendered rows and inherits daemon keywords', () => {
  const hits = (query: string, enabled = true, confirmed = true) =>
    Object.entries(listenerRows(query, enabled, confirmed))
      .filter(([, show]) => show)
      .map(([key]) => key)
  expect(hits('QR code')).toEqual(['qr'])
  expect(hits('daemon QR')).toEqual(['qr'])
  expect(hits('QR', false)).toEqual([])
  expect(hits('QR', true, false)).toEqual([])
  expect(hits('interfaces')).toEqual(['port'])
  expect(hits('local hostname')).toEqual(['details'])
  expect(hits('port')).toEqual(hits(''))
})

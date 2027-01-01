import type { WakuClient } from '@waku/client'
import { expect, test } from 'bun:test'
import { createProjectBrowser } from './project-browser'

function fixture() {
  const reads: ReturnType<typeof Promise.withResolvers<unknown>>[] = []
  const paths: (string | null)[] = []
  let connected = true
  let notify: (state: 'connected' | 'disconnected') => void = () => {}
  const client = {
    get connected() {
      return connected
    },
    subscribeConnectionState(listener: typeof notify) {
      notify = listener
      listener('connected')
      return () => {
        notify = () => {}
      }
    },
    request({ operation }: { operation: { path: string | null } }) {
      paths.push(operation.path)
      const read = Promise.withResolvers<unknown>()
      reads.push(read)
      return read.promise
    },
  } as unknown as WakuClient
  const browser = createProjectBrowser(client)
  const stop = browser.listen()
  function resolve(index: number, path: string) {
    reads[index].resolve({
      type: 'workspace',
      result: { type: 'directory', path, parent: null, entries: [] },
    })
  }
  function reconnect() {
    connected = false
    notify('disconnected')
    connected = true
    notify('connected')
  }
  return { browser, paths, reads, resolve, reconnect, stop }
}

test('typing supersedes a pending browse and Enter can retry the same failed directory', async () => {
  const { browser, paths, reads, resolve, stop } = fixture()
  browser.edit('/checkout')
  resolve(0, '/home')
  await Promise.resolve()
  expect(browser.state.entered).toBe('/checkout')
  const failed = browser.browse(browser.state.entered)
  reads[1].reject(new Error('missing'))
  await failed
  expect(browser.state.error).toBe('missing')
  const retry = browser.browse(browser.state.entered)
  resolve(2, '/resolved/checkout')
  await retry
  expect(paths).toEqual([null, '/checkout', '/checkout'])
  expect(await browser.open(async (path) => path)).toBe('/resolved/checkout')
  const deleted = browser.browse(browser.state.entered)
  reads[3].reject(new Error('removed'))
  await deleted
  expect(browser.state.directory).toBeNull()
  expect(await browser.open(async (path) => path)).toBeUndefined()
  stop()
})

test('an open locks the folder until completion and cannot outlive its connection', async () => {
  const { browser, paths, resolve, reconnect, stop } = fixture()
  resolve(0, '/old')
  await Promise.resolve()
  const pending = Promise.withResolvers<void>()
  const opened: string[] = []
  async function select(path: string, current: () => boolean) {
    opened.push(path)
    await pending.promise
    if (current()) opened.push('selected')
    throw new Error('old failure')
  }
  const first = browser.open(select)
  browser.edit('/another')
  await browser.browse('/another')
  await browser.open(select)
  expect(paths).toEqual([null])
  expect(browser.state.entered).toBe('/old')
  expect(opened).toEqual(['/old'])
  reconnect()
  expect(browser.state.directory).toBeNull()
  resolve(1, '/new')
  await Promise.resolve()
  const saving = Promise.withResolvers<string>()
  const second = browser.open(async () => saving.promise)
  pending.resolve()
  await first
  expect(opened).toEqual(['/old'])
  expect(browser.state.error).toBeNull()
  expect(browser.state.saving).toBe(true)
  stop()
  saving.resolve('/new')
  expect(await second).toBeUndefined()
})

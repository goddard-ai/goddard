import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import {
  revisedScreen,
  watchDesktopWireframes,
  readPlanCompanion,
  watchPlanCompanion,
  type PlanPreview,
} from './plan-wireframe'

const plan = 'plans/sub/ui.md'
const json = 'plans/sub/ui.wireframe.json'
const html = 'plans/sub/ui.wireframe.html'
const body = '{"version":1,"name":"UI"}'

function fixture(paths: string[]) {
  const calls: string[] = []
  const state = { paths, read: async () => body }
  let change: (() => void) | undefined
  let connect: ((status: string) => void) | undefined
  const client = {
    async request({ operation }: { operation: { type: string; path: string } }) {
      calls.push(operation.type + ' ' + operation.path)
      const result =
        operation.type === 'listFiles'
          ? { type: 'files', files: state.paths.map((path) => ({ path, directory: false })) }
          : { type: 'file', content: await state.read(), path: operation.path }
      return { type: 'boss', result }
    },
    subscribeTaskState(listener: () => void) {
      change = listener
      return () => {
        change = undefined
      }
    },
    subscribeConnectionState(listener: (status: string) => void) {
      connect = listener
      listener('connected')
      return () => {
        connect = undefined
      }
    },
  } as unknown as WakuClient
  return {
    state,
    calls,
    client,
    change: () => change?.(),
    connect: (status: string) => connect?.(status),
  }
}

test('disabled or unrelated plans perform no file reads', () => {
  const f = fixture([json])
  for (const [path, enabled] of [
    [plan, false],
    ['ui.txt', true],
  ] as const) {
    const published: PlanPreview[] = []
    watchPlanCompanion(f.client, path, enabled, (value) => published.push(value))()
    expect(published).toEqual([null])
  }
  expect(f.calls).toEqual([])
})

test('invalid sibling HTML reports an error without falling back to JSON', async () => {
  const f = fixture([json, html])
  f.state.read = async () => '<invalid>'
  await expect(readPlanCompanion(f.client, plan)).rejects.toThrow('goddard-wireframe-version')
  expect(f.calls).toEqual(['listFiles plans/sub', 'readFile ' + html])
  f.state.paths = ['other/ui.wireframe.json']
  expect(await readPlanCompanion(f.client, plan)).toBeNull()
})

test('missing files disappear but read errors and invalid documents remain visible', async () => {
  const f = fixture([json])
  f.state.read = async () => '{'
  await expect(readPlanCompanion(f.client, plan)).rejects.toThrow('malformed')
  f.state.read = async () => {
    throw new Error('Read failed')
  }
  await expect(readPlanCompanion(f.client, plan)).rejects.toThrow('Read failed')
  f.state.read = async () => {
    f.state.paths = []
    throw new Error('Removed')
  }
  expect(await readPlanCompanion(f.client, plan)).toBeNull()
})

test('reconnect and newer revisions supersede stale companion responses', async () => {
  const f = fixture([json])
  const published: PlanPreview[] = []
  const pending: ((source: string) => void)[] = []
  f.state.read = () => new Promise((resolve) => pending.push(resolve))
  const stop = watchPlanCompanion(f.client, plan, true, (value) => published.push(value))
  await Bun.sleep(0)
  f.connect('disconnected')
  f.connect('connected')
  await Bun.sleep(0)
  f.change()
  pending[1]('bad')
  await Bun.sleep(0)
  pending[2](body)
  pending[0]('bad')
  await Bun.sleep(0)
  expect(published).toEqual([
    { type: 'json', path: json, document: { version: 1, name: 'UI', screens: [] } },
  ])
  f.change()
  await Bun.sleep(0)
  stop()
  pending[3]('bad')
  await Bun.sleep(0)
  expect(published).toHaveLength(1)
})

test('desktop opt-in guards remote reads and disabling retires outstanding results', async () => {
  const remote = fixture([json])
  const published: PlanPreview[] = []
  let setting!: (settings: { wireframes_experiment_enabled: boolean }) => void
  let finish!: (result: unknown) => void
  const desktop = {
    request: () =>
      new Promise((resolve) => {
        finish = resolve
      }),
    subscribeSettings(listener: typeof setting) {
      setting = listener
      return () => {}
    },
    subscribeConnectionState(listener: (status: string) => void) {
      listener('connected')
      return () => {}
    },
  } as unknown as WakuClient
  const toggle = (enabled: boolean) => setting({ wireframes_experiment_enabled: enabled })
  const stop = watchDesktopWireframes(desktop, remote.client, plan, (value) =>
    published.push(value),
  )
  toggle(false)
  finish({ type: 'settings', settings: { wireframes_experiment_enabled: true } })
  await Bun.sleep(0)
  expect(remote.calls).toEqual([])
  toggle(true)
  await Bun.sleep(0)
  expect(remote.calls).toEqual(['listFiles plans/sub', 'readFile ' + json])
  expect(published[0]).toMatchObject({ type: 'json' })
  let resume!: (content: string) => void
  remote.state.read = () =>
    new Promise((resolve) => {
      resume = resolve
    })
  remote.change()
  await Bun.sleep(0)
  toggle(false)
  resume(body)
  remote.change()
  await Bun.sleep(0)
  expect(published).toHaveLength(2)
  expect(published[1]).toBeNull()
  expect(remote.calls).toHaveLength(4)
  stop()
})

test('HTML screen selection follows stable IDs through reorder and resets across documents', async () => {
  const f = fixture([html])
  const source = (id: string, screens: string[]) =>
    `<meta name="goddard-wireframe-version" content="1"><meta name="goddard-wireframe-id" content="${id}">` +
    screens.map((screen) => `<section data-wireframe-screen="${screen}"></section>`).join('')
  f.state.read = async () => source('plan', ['tasks', 'empty'])
  const original = await readPlanCompanion(f.client, plan)
  for (const [id, screens, expected] of [
    ['plan', ['empty', 'tasks'], 1],
    ['plan', ['empty'], 0],
    ['other', ['empty', 'tasks'], 0],
  ] as const) {
    f.state.read = async () => source(id, [...screens])
    const updated = await readPlanCompanion(f.client, plan)
    expect(revisedScreen(original, 0, updated!)).toBe(expected)
  }
})

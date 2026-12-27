import { expect, test } from 'bun:test'
import type { Command, ResponsePayload, WakuClient, WakuConnectionState } from '@waku/client'
import { planHasContent, watchPlanDocument, type PlanDocument } from './plan-document'
import { closePanelTab, openPanelTab, syncPlanTab, type PanelTabs } from './panel-tabs'
import { encodePanelLayout } from './panel-layout'

function fixture() {
  const calls: Command[] = []
  const pending: Array<(response: ResponsePayload) => void> = []
  let connection: ((status: WakuConnectionState) => void) | undefined
  let change: (() => void) | undefined
  const client = {
    request(command: Command) {
      calls.push(command)
      return new Promise<ResponsePayload>((resolve) => pending.push(resolve))
    },
    subscribeConnectionState(listener: (status: WakuConnectionState) => void) {
      connection = listener
      listener('connected')
      return () => {
        connection = undefined
      }
    },
    subscribeTaskState(listener: () => void) {
      change = listener
      return () => {
        change = undefined
      }
    },
  } as unknown as WakuClient
  const published: PlanDocument[] = []
  const stop = watchPlanDocument(client, 'task', (doc) => published.push(doc))
  return {
    calls,
    published,
    stop,
    change: () => change?.(),
    connect: (status: WakuConnectionState) => connection?.(status),
    async resolve(index: number, content?: string) {
      pending[index](
        content === undefined
          ? { type: 'ack' }
          : {
              type: 'boss',
              result: {
                type: 'planPreview',
                content,
                reviewed: { ownerId: 'owner', planId: 'plan', contentDigest: 'digest-' + index },
              },
            },
      )
      await Bun.sleep(0)
    },
  }
}

test('plan refresh coalesces broadcasts and keeps the exact review identity with its text', async () => {
  const f = fixture()
  expect(f.calls).toEqual([{ type: 'boss', operation: { type: 'previewPlan', plan: 'task' } }])
  f.change()
  f.change()
  expect(f.calls).toHaveLength(1)
  await f.resolve(0, 'old')
  expect(f.published).toEqual([])
  expect(f.calls).toHaveLength(2)
  await f.resolve(1, '# New\n')
  expect(f.published).toEqual([
    {
      content: '# New\n',
      reviewed: { ownerId: 'owner', planId: 'plan', contentDigest: 'digest-1' },
    },
  ])
  f.change()
  expect(f.published).toHaveLength(1)
  await f.resolve(2)
  expect(f.published[1]).toHaveProperty('error')
  expect(f.calls).toHaveLength(3)
  f.change()
  await f.resolve(3, 'recovered')
  expect(f.published[2]).toHaveProperty('content', 'recovered')
  f.stop()
})

test('disconnect, reconnect and switching sessions invalidate late plan reads', async () => {
  const f = fixture()
  f.connect('disconnected')
  f.change()
  expect(f.calls).toHaveLength(1)
  f.connect('connected')
  await f.resolve(1, 'current')
  await f.resolve(0, 'stale')
  f.change()
  f.stop()
  await f.resolve(2, 'left')
  f.change()
  f.connect('connected')
  expect(f.calls).toHaveLength(3)
  expect(f.published).toHaveLength(1)
  expect(f.published[0]).toHaveProperty('content', 'current')
})

test('a plan mounts only once, stays first and pinned, and never takes an existing selection', () => {
  const scope = 'task:t'
  const path = 'plans/feature.md'
  const empty: PanelTabs = { tabs: [], selected: {} }
  expect(syncPlanTab(empty, scope, path, false)).toBe(empty)
  const first = syncPlanTab(empty, scope, path, true)
  expect(first.selected[scope]).toBe(first.tabs[0].id)
  expect(first.tabs[0].label).toBe('feature.md')
  expect(closePanelTab(first, first.tabs[0])).toBe(first)
  expect(syncPlanTab(first, scope, path, true)).toBe(first)
  expect(syncPlanTab(first, scope, path, false)).toBe(first)
  const existing = openPanelTab(empty, { kind: 'browser', id: 'web', scope, url: '' })
  const mixed = syncPlanTab(existing, scope, path, true)
  expect(mixed.tabs.map((tab) => tab.kind)).toEqual(['plan', 'browser'])
  expect(mixed.selected[scope]).toBe('web')
  expect(closePanelTab(mixed, mixed.tabs[1])).toEqual(first)
  expect(syncPlanTab(mixed, scope, null, false)).toEqual(existing)
  expect(
    encodePanelLayout(
      { scope, treeScope: 'local', storageScope: 'local', local: true, cwd: '/work', task: 't' },
      first.tabs,
      first.tabs[0].id,
      undefined,
    ),
  ).not.toContain(path)
})

test('missing, rejected and whitespace-only previews leave the initial strip alone', async () => {
  const f = fixture()
  expect(planHasContent(null)).toBeFalse()
  await f.resolve(0, '  \n ')
  expect(planHasContent(f.published[0])).toBeFalse()
  f.change()
  await f.resolve(1)
  expect(planHasContent(f.published[1])).toBeFalse()
  f.change()
  await f.resolve(2, '# First draft')
  expect(planHasContent(f.published[2])).toBeTrue()
  f.stop()
})

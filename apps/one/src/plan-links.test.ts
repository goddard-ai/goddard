import { expect, test } from 'bun:test'
import type { WakuClient, Command, WakuConnectionState } from '@waku/client'
import { planLink, planLanding } from './plan-links'
import { watchLinkedDocument, type LinkedDocument } from './plan-document'
import { syncPlanTab, openPlanFile, closePanelTab } from './panel-tabs'
import { encodePanelLayout } from './panel-layout'

const source = 'plans/feature.md'

test('plan links resolve against the daemon files root and preserve Markdown destinations', () => {
  expect(planLink(source, './details/a%20b.md?raw=true#User%20Flow')).toEqual({
    kind: 'file',
    path: 'plans/details/a b.md',
    location: { heading: 'User Flow' },
  })
  expect(planLink(source, '../memory/plans/other.md:17:2')).toEqual({
    kind: 'file',
    path: 'plans/other.md',
    location: { line: 17 },
  })
  expect(planLink(source, '../notes.md#L12C2')).toEqual({
    kind: 'file',
    path: 'notes.md',
    location: { line: 12 },
  })
  expect(planLink(source, '#overview')).toEqual({
    kind: 'file',
    path: source,
    location: { heading: 'overview' },
  })
  for (const bad of [
    '../../x.md',
    '../%2e%2e%2fother.md',
    '%2Fother.md',
    'file:///tmp/x.md',
    '//host/x.md',
    'C:/x.md',
    'a%5cb.md',
    'a%00.md',
    'bad%.md',
    'feature.md',
    'javascript:foo.md',
    'data:text/plain,x.md',
    'test.ts',
  ])
    expect(planLink(source, bad)).toBeNull()
})

test('task routes keep their message target and never fall through to external links', () => {
  const id = '01234567-89ab-cdef-0123-456789abcdef'
  expect(planLink(source, 'goddard://task/' + id + '?message=' + id)).toEqual({
    kind: 'task',
    task: { taskId: id, messageId: id },
  })
  expect(planLink(source, 'goddard://task/bad')).toBeNull()
  for (const url of ['https://example.org/doc.md', 'mailto:a@example.org'])
    expect(planLink(source, url)).toEqual({ kind: 'external', url })
})

test('anchor jumps keep entire top-level blocks and reference definitions', () => {
  const text = [
    '# Overview',
    '',
    '- alpha',
    '- beta',
    '',
    '~~~js',
    'hello',
    '~~~',
    '',
    '# Flow',
    '',
    '[docs][d]',
    '',
    '[d]: notes.md',
  ].join('\n')
  expect(planLanding(text, { line: 4 })?.after).toContain('- alpha\n- beta')
  expect(planLanding(text, { line: 7 })?.after).toContain('~~~js\nhello\n~~~')
  const split = planLanding(text, { heading: 'flow' })
  expect(split?.after).toStartWith('[d]: notes.md\n\n# Flow')
  expect(split?.before).toContain('[d]: notes.md')
  expect(planLanding(text, { heading: 'missing' })).toBeNull()
  expect(planLanding('text[^a]\n\n# Section\n\n[^a]: note', { heading: 'section' })).toBeNull()
})

test('linked files reuse closable task tabs and never persist into a workspace layout', () => {
  const scope = 'task:abc'
  const initial = syncPlanTab({ tabs: [], selected: {} }, scope, source, true)
  const linked = openPlanFile(initial, scope, source, 'plans/other.md')
  const again = openPlanFile(linked, scope, source, 'plans/other.md', { line: 7 })
  expect(again.tabs).toHaveLength(2)
  expect(again.tabs[1]).toMatchObject({ kind: 'planFile', location: { line: 7 } })
  expect(openPlanFile(again, scope, source, source).selected).toEqual(initial.selected)
  expect(openPlanFile(again, scope, 'plans/stale.md', 'x.md')).toBe(again)
  expect(closePanelTab(again, again.tabs[1]!)).toEqual(initial)
  expect(syncPlanTab(again, scope, null, false)).toEqual({ tabs: [], selected: {} })
  expect(
    encodePanelLayout(
      { scope, task: 'abc', treeScope: 'local', storageScope: 'local', cwd: '/repo', local: true },
      again.tabs,
      again.selected[scope],
      undefined,
    ),
  ).not.toContain('other.md')
})

test('linked tab reads only Boss file text, refreshes on changes and drops late results', async () => {
  const calls: Command[] = []
  const output: LinkedDocument[] = []
  let change!: () => void
  const client = {
    async request(command: Command) {
      calls.push(command)
      return {
        type: 'boss',
        result: { type: 'file', path: 'plans/ref.md', content: 'version ' + calls.length },
      }
    },
    subscribeConnectionState(listener: (state: WakuConnectionState) => void) {
      listener('connected')
      return () => {}
    },
    subscribeTaskState(listener: () => void) {
      change = listener
      return () => {}
    },
  } as unknown as WakuClient
  const stop = watchLinkedDocument(client, 'plans/ref.md', (doc) => output.push(doc))
  await Bun.sleep(0)
  expect(calls).toEqual([{ type: 'boss', operation: { type: 'readFile', path: 'plans/ref.md' } }])
  change()
  await Bun.sleep(0)
  change()
  stop()
  await Bun.sleep(0)
  expect(output).toEqual([{ content: 'version 1' }, { content: 'version 2' }])
})

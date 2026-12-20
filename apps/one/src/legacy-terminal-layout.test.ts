import { test, expect } from 'bun:test'
import type { ResponsePayload } from '@waku/client'
import { importLegacyTerminals } from './legacy-terminal-layout'
import { paneIds } from './terminal-panes'
import { terminalRows } from './terminal-sidebar'
const a = crypto.randomUUID(),
  b = crypto.randomUUID(),
  c = crypto.randomUUID(),
  d = crypto.randomUUID()
const catalog = {
  type: 'taskState',
  sessions: [
    { id: 'task', project_id: 'p', workspace: { kind: 'worktree', path: '/checkout' } },
    { id: 'private', project_id: 'p', incognito: true },
  ],
  projects: [{ id: 'p', path: '/repo' }],
} as unknown as Extract<ResponsePayload, { type: 'taskState' }>
test('GPUI terminal records restore local directories and nested splits with fresh deferred IDs', () => {
  const records = {
    app_state_version: 1,
    selected_terminal: a,
    sidebar_collapsed_groups: ['terminals'],
    terminals: [
      {
        id: a,
        session: 'task',
        pinned: true,
        opened_at: 1_700_000_000,
        custom_title: 'Build',
        last_working_directory: '/checkout/src',
        panes: [b, c],
        pane_layout: {
          Split: {
            down: false,
            first: { Pane: a },
            second: { Split: { down: true, first: { Pane: b }, second: { Pane: c } } },
          },
        },
      },
      { id: b, session: 'task', pane_of: a },
      { id: c, session: 'task', pane_of: a },
    ],
  }
  const before = JSON.stringify(records)
  const result = importLegacyTerminals(records, catalog, false)
  const [first, second, third] = result.terminals
  expect(first.id).not.toBe(a)
  expect(first).toMatchObject({
    cwd: '/checkout',
    owner: 'task',
    pinned: true,
    openedAt: 1_700_000_000_000,
    customTitle: 'Build',
    deferred: true,
    shell: { workingDirectory: '/checkout/src' },
  })
  expect(result.groups).toEqual([
    { down: false, first: first.id, second: { down: true, first: second.id, second: third.id } },
  ])
  expect(result.selected).toBe(first.id)
  expect(result.expanded).toBe(false)
  expect(JSON.stringify(records)).toBe(before)
})
test('legacy grids preserve each pane once and stale membership leaves an independent row', () => {
  const terminals = [a, b, c, d].map((id, index) => ({
    id,
    working_directory: '/repo',
    pane_of: index ? a : undefined,
    panes: index ? [] : [b, c, d],
  }))
  const result = importLegacyTerminals({ app_state_version: 1, terminals }, catalog, false)
  expect(paneIds(result.groups[0])).toEqual(result.terminals.map((item) => item.id))
  expect(result.groups[0]).toMatchObject({
    down: true,
    first: { down: false },
    second: { down: false },
  })
  terminals[1].pane_of = undefined
  const repaired = importLegacyTerminals({ app_state_version: 1, terminals }, catalog, false)
  expect(paneIds(repaired.groups[0])).not.toContain(
    repaired.terminals.find((item) => item.legacyScrollbackId === b)!.id,
  )
})
test('a dragged older terminal remains grouped under its newer owner across tasks and directories', () => {
  const mixedCatalog = {
    ...catalog,
    sessions: [
      ...catalog.sessions,
      { id: 'other', project_id: 'p', workspace: { kind: 'worktree', path: '/other-checkout' } },
    ],
  } as typeof catalog
  const terminals = [
    { id: b, session: 'other', pane_of: a, last_working_directory: '/other-checkout/sub' },
    { id: c, working_directory: '/independent' },
    { id: a, session: 'task', panes: [b], last_working_directory: '/checkout/src' },
  ]
  const result = importLegacyTerminals({ app_state_version: 1, terminals }, mixedCatalog, false)
  const row = terminalRows(result.terminals, result.groups).find(
    (item) => item.members.length === 2,
  )!
  expect(row.anchor.owner).toBe('task')
  expect(row.members.map((item) => [item.owner, item.cwd])).toEqual([
    ['task', '/checkout'],
    ['other', '/other-checkout'],
  ])
  expect(row.members[1].shell.workingDirectory).toBe('/other-checkout/sub')
  expect(result.terminals[0].cwd).toBe('/independent')
})
test('unknown owner, private task and ambiguous remote paths never import as local shells', () => {
  const terminals = [
    { id: a, working_directory: '/remote/path' },
    { id: b, session: 'removed', working_directory: '/repo' },
    { id: c, session: 'private' },
    { id: d, working_directory: '/repo', last_working_directory: '/repo/../remote' },
  ]
  expect(
    importLegacyTerminals({ app_state_version: 1, terminals }, catalog, true).terminals,
  ).toEqual([])
})

test('unknown desktop state versions are rejected before reading terminal records', () => {
  expect(() =>
    importLegacyTerminals(
      { app_state_version: 2, terminals: [{ id: a, working_directory: '/repo' }] },
      catalog,
      false,
    ),
  ).toThrow('Invalid desktop terminal layout')
})

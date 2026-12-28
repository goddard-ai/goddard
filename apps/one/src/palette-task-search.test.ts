import { expect, test } from 'bun:test'
import type { AgentSession } from '@waku/client'
import { parseSessionMessageSearch } from '@waku/client/session-search'
import {
  literalPaletteMatch,
  orderPaletteResults,
  paletteFiltersOnly,
  paletteTaskAllowed,
  paletteTaskMatch,
} from './palette-task-search'
import type { RemotePaletteTask } from './remote-palette'

const task = {
  id: 'one',
  project_id: 'remote:p',
  title: 'New task',
  auto_title: 'Deploy service',
  detail_loaded: false,
  status: 'working',
  model: 'test-model',
  workspace: { kind: 'worktree', name: 'my-checkout', path: '/tmp/tree', branch: 'release/42' },
} as AgentSession

test('filter-only search lists eligible tasks without a text or transcript match', () => {
  const parsed = parseSessionMessageSearch('project:"Remote App" status:busy archived:any limit:2')
  expect(paletteFiltersOnly(parsed)).toBe(true)
  const allowed = (item: AgentSession, focus: string | null = null) =>
    paletteTaskAllowed(item, parsed, new Set(['remote:p']), focus)
  expect(allowed(task)).toBe(true)
  expect(allowed({ ...task, archived_at: 5 })).toBe(true)
  expect(allowed(task, 'other')).toBe(false)
  expect(allowed({ ...task, project_id: 'p' })).toBe(false)
  expect(allowed({ ...task, status: 'idle' })).toBe(false)
  expect(allowed({ ...task, boss_managed: true })).toBe(false)
  expect(allowed({ ...task, side_chat_of: 'parent' })).toBe(false)
  expect(paletteTaskMatch(parsed.text, task).rank).toBe(0)
  for (const query of ['', '  ', 'status:running', 'project:app term'])
    expect(paletteFiltersOnly(parseSessionMessageSearch(query))).toBe(false)
})

test('title matching takes precedence over fuzzy project and checkout metadata', () => {
  const remote = { projectLabel: 'My App', projectPath: '/opt/project' } as RemotePaletteTask
  for (const text of [
    'my app',
    '/opt/project',
    'my-checkout',
    '/tmp/tree',
    'release/42',
    'test-model',
  ]) {
    const result = paletteTaskMatch(text, task, undefined, remote)
    expect(result.label).toBe('Deploy service')
    expect(result.rank).not.toBeNull()
    expect(literalPaletteMatch(text, result.label)).toBe(false)
  }
  expect(literalPaletteMatch('de', 'Deploy service')).toBe(false)
  expect(literalPaletteMatch('de', 'DE')).toBe(true)
  expect(literalPaletteMatch('deploy', 'Deploy service')).toBe(true)
})

const rows = Array.from({ length: 16 }, (_, i) => ({
  id: 'task:' + i,
  label: 'Task ' + i,
  rank: 0,
  recency: i,
}))

test('sidebar preference precedes recency and the desktop cap follows filtering', () => {
  const first = { ...rows[0]!, inSidebar: true }
  const entries = [first, ...rows.slice(1)]
  expect(orderPaletteResults(entries, '')).toHaveLength(12)
  expect(orderPaletteResults(entries, '', 2)).toEqual([first, rows[15]!])
  expect(orderPaletteResults(entries, '', 0)).toEqual([])
})

test('a late transcript upgrades one row and keeps the selected task within the cap', () => {
  const hit = { ...rows[4]!, content: true, relevance: 3 }
  const entries = [...rows, hit, { ...hit, relevance: 1 }]
  expect(orderPaletteResults(entries, 'query', 2, 'task:0')).toEqual([rows[0]!, hit])
  expect(orderPaletteResults(entries, 'query', 2)).toEqual([hit, rows[15]!])
})

test('literal custom command matches precede stronger fuzzy commands and tasks', () => {
  const custom = { id: 'custom-command-1', label: 'Deploy', rank: 10, recency: 0 }
  const builtIn = { ...custom, id: 'other', label: 'Open', rank: 100 }
  const title = { ...rows[0]!, rank: 120 }
  expect(orderPaletteResults([builtIn, title, custom], 'deploy')).toEqual([custom, title, builtIn])
})

test('a short query cannot push the entire task section past the palette limit', () => {
  const commands = Array.from({ length: 70 }, (_, i) => ({
    id: 'command-' + i,
    label: 'Open ' + i,
    rank: 10,
    recency: 0,
  }))
  const results = orderPaletteResults([...commands, ...rows], 'o')
  expect(results).toHaveLength(60)
  expect(results.slice(-12)).toEqual(rows.slice(-12).reverse())
})

test('Down from a highlighted command or task reaches the next transcript match', () => {
  const before = { ...rows[2]!, rank: 3 }
  const command = { id: 'new-task', label: 'New task', rank: 10, recency: 0 }
  const first = { ...rows[0]!, content: true, relevance: 2 }
  const second = { ...rows[1]!, content: true, relevance: 1 }
  const entries = [second, command, first, before, rows[3]!]
  expect(orderPaletteResults(entries, 'new', 4, before.id)).toEqual([
    command,
    before,
    first,
    second,
    rows[3]!,
  ])
  expect(orderPaletteResults(entries, 'new', 4, command.id)).toEqual([
    command,
    first,
    second,
    before,
    rows[3]!,
  ])
  expect(orderPaletteResults(entries, 'new', 4, second.id)).toEqual([
    command,
    second,
    first,
    before,
    rows[3]!,
  ])
})

test('matching titles keep their host and worktree labels', () => {
  const remote = { detail: 'My App · East' } as RemotePaletteTask
  const other = { ...task, workspace: { kind: 'newWorktree', baseBranch: 'main' } } as AgentSession
  const titles = [task, other].map((item) =>
    paletteTaskMatch('Deploy', item, undefined, remote, undefined, true),
  )
  expect(titles.map((row) => row.label)).toEqual(['Deploy service', 'Deploy service'])
  expect(titles.map((row) => row.detail)).toEqual([
    'My App · East · #my-checkout',
    'My App · East · #main',
  ])
})

test('query order uses the strongest score within each desktop section', () => {
  const strong = { id: 'new-task', label: 'New task', rank: 200, recency: 0 }
  const weak = { ...strong, id: 'other', rank: 5 }
  const setting = { ...strong, id: 'settings', rank: 90, section: 'settings' as const }
  const prompt = { ...strong, id: 'prompt', rank: 90, section: 'prompts' as const }
  const task = { ...rows[0]!, rank: 90 }
  expect(orderPaletteResults([setting, task, prompt, strong, weak], 'new')).toEqual([
    strong,
    weak,
    prompt,
    task,
    setting,
  ])
})

test('late matches reserve the previously highlighted command even at the result cap', () => {
  const commands = Array.from({ length: 60 }, (_, i) => ({
    id: 'command-' + i,
    label: 'Open ' + i,
    rank: 10,
    recency: 0,
  }))
  const hits = rows.slice(0, 12).map((row) => ({ ...row, content: true }))
  const ranked = orderPaletteResults([...commands, ...hits], 'o', 12, 'command-59')
  expect(ranked).toHaveLength(60)
  expect(ranked.slice(-13)).toEqual([commands[59]!, ...hits.reverse()])
})

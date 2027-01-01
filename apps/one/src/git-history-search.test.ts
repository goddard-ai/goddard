import type { WakuClient } from '@waku/client'
import { expect, test } from 'bun:test'
import {
  historyScope,
  historySearchChange,
  historySearchKey,
  historySelection,
  readHistorySearch,
  restoreHistoryFocus,
} from './git-history-search'

function key(key: string) {
  return { key, ctrlKey: false, metaKey: false, altKey: false, shiftKey: false, repeat: false }
}
test('commit search arrows wrap at both edges and recover from a shorter result set', () => {
  expect(historySearchKey(key('ArrowUp'), false, 'fix', 4, false)).toBe(-1)
  expect(historySearchKey({ ...key('ArrowDown'), repeat: true }, false, 'fix', 4, false)).toBe(1)
  expect(historySelection(0, 4, -1)).toBe(3)
  expect(historySelection(3, 4, 1)).toBe(0)
  expect(historySelection(8, 3, -1)).toBe(1)
  expect(historySelection(0, 1, -1)).toBe(0)
  expect(historySearchKey(key('ArrowDown'), false, 'fix', 0, false)).toBeNull()
})
test('Enter retries a failed first page but opens a loaded selection after a later page fails', () => {
  const enter = key('Enter')
  expect(historySearchKey(enter, false, 'fix', 0, true)).toBe('retry')
  expect(historySearchKey(enter, false, 'fix', 2, true)).toBe('open')
  expect(historySearchKey(enter, false, 'fix', 0, false)).toBeNull()
  expect(historySearchKey({ ...enter, repeat: true }, false, 'fix', 2, false)).toBeNull()
})
test('Escape clears nonempty input and composition or modified keys pass through', () => {
  expect(historySearchKey(key('Escape'), false, ' ', 0, false)).toBe('clear')
  expect(historySearchKey(key('Escape'), false, '', 0, false)).toBeNull()
  for (const name of ['Escape', 'Enter', 'ArrowUp', 'ArrowDown']) {
    expect(historySearchKey(key(name), true, 'a', 2, false)).toBeNull()
    expect(historySearchKey({ ...key(name), metaKey: true }, false, 'a', 2, false)).toBeNull()
  }
})

test('only changes to the trimmed query debounce search for the current scope and revision', () => {
  const page = historySearchChange('', ' fix ', 'repo:1', false)!
  expect(page.delay).toBe(180)
  expect(page.key).toBe(JSON.stringify(['repo:1', 'fix', false]))
  expect(page.key).not.toBe(historySearchChange('', 'fix', 'repo:1', true)?.key)
  expect(page.key).not.toBe(historySearchChange('', 'fix', 'repo:2', false)?.key)
  expect(historySearchChange('fix', ' fix ', 'repo:1', false)).toBeNull()
  expect(historySearchChange('fix', '', 'repo:1', false)?.delay).toBe(0)
})

test('closing the overview focuses the current search or its panel after the query clears', () => {
  const focused: string[] = []
  const panel = { focus: () => focused.push('panel') }
  const input = {
    value: 'fix',
    closest: () => panel,
    focus: () => focused.push('input'),
  } as unknown as HTMLInputElement
  restoreHistoryFocus(input)
  input.value = ' '
  restoreHistoryFocus(input)
  restoreHistoryFocus(null, panel)
  expect(focused).toEqual(['input', 'panel', 'panel'])
})

test('history scope labels preserve literal branches and map to the same daemon scope across locales', () => {
  expect(historyScope('ja', 'fix/%{name}', false, 'main', false)).toEqual({
    current: 'fix/%{name}',
    all: 'すべてのブランチとタグ',
    scope: { type: 'head' },
  })
  expect(historyScope('zh-CN', 'work', true, null, false)).toEqual({
    current: '默认基准分支',
    all: '所有分支和标签',
    scope: { type: 'base', branch: null },
  })
  expect(historyScope('en', 'work', true, 'release/next', false)).toEqual({
    current: 'release/next',
    all: 'All branches and tags',
    scope: { type: 'base', branch: 'release/next' },
  })
})

test('all refs takes precedence without losing the base scope label', () => {
  for (const locale of ['en', 'ja', 'zh-CN'] as const) {
    const selected = historyScope(locale, 'work', true, 'release/next', true)
    expect(selected.scope).toEqual({ type: 'allRefs' })
    expect(selected.current).toBe('release/next')
  }
})

test('reopening search follows the SHA through sparse pages and stops at the prior page budget', async () => {
  for (const sha of ['moved', 'missing', 'first']) {
    const offsets: number[] = []
    const client = {
      async request({ operation }: any) {
        offsets.push(operation.offset)
        const first = operation.offset === 0
        return { type: 'workspace', result: {
          type: 'commitSearch',
          entries: (first ? ['first', 'shared'] : ['shared', 'moved']).map(sha => ({ sha })),
          next_offset: first ? 128 : 401,
        } }
      },
    } as unknown as WakuClient
    const page = await readHistorySearch(client, '/repo', { type: 'head' }, 'fix', 0,
      () => true, { sha, pages: 2 })
    expect(offsets).toEqual(sha === 'first' ? [0] : [0, 128])
    expect(page?.index).toBe(sha === 'first' ? 0 : sha === 'moved' ? 2 : -1)
    expect(page?.next).toBe(sha === 'first' ? 128 : 401)
    expect(page?.failed).toBe(false)
  }
})

test('a failed restoration retains earlier matches for retry and a closed search stops reading', async () => {
  for (const cancel of [false, true]) {
    let active = true
    const offsets: number[] = []
    const client = {
      async request({ operation }: any) {
        offsets.push(operation.offset)
        if (operation.offset) throw new Error('offline')
        active = !cancel
        return { type: 'workspace', result: {
          type: 'commitSearch', entries: [{ sha: 'first' }], next_offset: 97,
        } }
      },
    } as unknown as WakuClient
    const result = await readHistorySearch(client, '/repo', { type: 'allRefs' }, 'fix', 0,
      () => active, { sha: 'later', pages: 3 })
    expect(offsets).toEqual(cancel ? [0] : [0, 97])
    expect(result).toEqual(cancel ? undefined : {
      entries: [{ sha: 'first' }], next: 97, pages: 1, index: -1, failed: true,
    })
  }
})

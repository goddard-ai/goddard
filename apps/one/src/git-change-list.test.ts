import { expect, test } from 'bun:test'
import { changeSections, changeStatus, discardPrompt } from './git-change-list'
import { gitDiscardTarget } from './git-discard'

const tracked = {
  path: 'nested/{path}/%{path}.ts',
  status: 'M',
  additions: 0,
  deletions: 1,
  untracked: false,
}
const added = { ...tracked, path: 'new.txt', status: 'A', additions: 3, deletions: 0 }
const checkout = {
  branch: 'feature',
  origin_url: null,
  upstream: null,
  can_push: false,
  merge_base: null,
  land_target: null,
}

test('partially staged paths retain both sets of counts in daemon order', () => {
  const unstaged = [tracked, { ...added, status: '?', untracked: true }]
  const staged = [{ ...tracked, additions: 5, deletions: 0 }]
  expect(changeSections({ staged, unstaged })).toEqual([
    { staged: false, label: 'git_panel.changes', heading: true, files: unstaged },
    { staged: true, label: 'git_panel.staged', heading: true, files: staged },
  ])
})

test('empty groups disappear and only an unstaged-only list omits its heading', () => {
  expect(changeSections({ staged: [], unstaged: [] })).toEqual([])
  expect(changeSections({ staged: [], unstaged: [tracked] })).toEqual([
    { staged: false, label: 'git_panel.changes', heading: false, files: [tracked] },
  ])
  expect(changeSections({ staged: [added], unstaged: [] })).toEqual([
    { staged: true, label: 'git_panel.staged', heading: true, files: [added] },
  ])
})

test('status colors follow the leading git code', () => {
  expect(['A', '??', 'D', 'R100', 'C', 'M', 'T'].map(changeStatus)).toEqual([
    'added',
    'added',
    'deleted',
    'moved',
    'moved',
    'modified',
    'modified',
  ])
})

test('both staged additions and untracked files warn about permanent deletion', () => {
  for (const changes of [
    { staged: [added], unstaged: [] },
    { staged: [], unstaged: [{ ...added, status: '?', untracked: true }] },
  ]) {
    const target = gitDiscardTarget({ ...checkout, ...changes }, added.path)!
    const prompt = discardPrompt('en', target)
    expect(prompt.confirm).toBe('Delete file')
    expect(prompt.description).toContain(
      'new.txt is not tracked by git and will be permanently deleted',
    )
    expect(discardPrompt('ja', target).confirm).toBe('ファイルを削除')
  }
})

test('tracked paths stay literal in localized HEAD restoration prompts', () => {
  const target = gitDiscardTarget(
    { ...checkout, staged: [tracked], unstaged: [tracked] },
    tracked.path,
  )!
  expect(discardPrompt('ja', target)).toEqual({
    title: '変更を破棄しますか？',
    description: tracked.path + ' を HEAD の状態に戻します — 元に戻せません。',
    confirm: '破棄',
  })
})

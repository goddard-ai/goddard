import { expect, test } from 'bun:test'
import { abortLabel, conflictDescription, conflictSummary } from './git-conflict-text'
import { landingResolutionPrompt } from './git-landing-recovery'
import { syncResolutionPrompt } from './git-sync'

test('recovery labels match the stopped operation and keep paths and branch names literal', () => {
  expect(abortLabel('zh-CN', 'merge')).toBe('中止合并')
  expect(abortLabel('ja', 'rebase')).toBe('リベースを中止')
  expect(
    conflictSummary('zh-CN', { in_progress: 'merge', files: ['src/日本語.ts', '%{base}.txt'] }),
  ).toBe('合并因冲突而停止 · src/日本語.ts, %{base}.txt')
  expect(conflictDescription('ja', { destination: 'dev' })).toContain('dev へのリベース')
  expect(conflictDescription('zh-CN', { landing: 'release/%{base}' })).toContain(
    '合入 release/%{base}',
  )
  expect(conflictDescription('en')).toContain('Pulling stopped')
})

for (const locale of ['en', 'ja', 'zh-CN'] as const) {
  test('pull, new base and landing instructions remain distinct in ' + locale, () => {
    for (const in_progress of ['rebase', 'merge'] as const) {
      const base = 'release/%{base}'
      const conflict = { in_progress, files: ['a.ts'] }
      const pull = syncResolutionPrompt('Conflict during ' + in_progress + ': a.ts', locale)!
      const change = syncResolutionPrompt(
        JSON.stringify({
          attempt: '1',
          target: { taskId: 'a', branch: 'topic', original: 'dev', destination: base },
          conflict,
        }),
        locale,
      )!
      const land = landingResolutionPrompt({ ...conflict, base }, locale)
      expect(pull).toContain(in_progress === 'rebase' ? '`git pull --rebase`' : '`git pull`')
      expect(change).toContain(base)
      expect(change).not.toContain('git branch -f')
      expect(land).toContain('git branch -f ' + base + ' HEAD')
      expect(land).toContain('git worktree list')
      expect(land.includes('git rebase --continue')).toBe(in_progress === 'rebase')
      expect(change.includes('git rebase --continue')).toBe(in_progress === 'rebase')
    }
  })
}

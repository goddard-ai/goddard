import { expect, test } from 'bun:test'
import type { AgentSession } from '@waku/client'
import { archiveConfirmation } from './archive-confirmation'
import type { ArchiveWarning } from './task-archive'

function warning(sweep: boolean, busy: boolean): ArchiveWarning {
  return {
    sweep,
    busy,
    task: { title: 'New task', auto_title: null } as AgentSession,
    preview: { files: [], unpushed_commits: [] },
  }
}

test('archive confirmation uses the task display title and keeps inserted names literal', () => {
  const request = warning(false, true)
  expect(archiveConfirmation(request, 'en').title).toBe('Archive this task?')
  request.task.auto_title = 'Fix %{name}'
  expect(archiveConfirmation(request, 'ja').title).toBe('Fix %{name} をアーカイブしますか？')
  request.task.title = 'Explicit'
  expect(archiveConfirmation(request, 'zh-CN').title).toBe('归档 Explicit？')
  request.task.title = ' '
  request.task.auto_title = 'New task'
  request.sweep = true
  expect(archiveConfirmation(request, 'ja').title).toBe('このタスクを休眠に移動しますか？')
})

test('both confirmations distinguish running turns, checkout changes and unpushed commits', () => {
  for (const sweep of [false, true]) {
    const request = warning(sweep, true)
    const action = sweep ? 'Moving to Dormant' : 'Archiving'
    expect(archiveConfirmation(request, 'en').description).toContain(action + ' stops it')
    request.preview.unpushed_commits.push('unpublished')
    expect(archiveConfirmation(request, 'en').description).toContain(action + ' stops the turn, snapshots')
    request.preview = { files: [{ path: 'a', status: 'M' }], unpushed_commits: [] }
    expect(archiveConfirmation(request, 'en').description).toContain(action + ' stops the turn, snapshots')
    request.busy = false
    expect(archiveConfirmation(request, 'en').description).toContain(action + ' snapshots it')
  }
})

import { expect, test } from 'bun:test'
import type { LandingJob, LandingView } from '@waku/client'
import { landingConfirmation, landingProgress } from './git-landing-labels'

test('landing confirmation explains both checkout and base effects with the actual commit count', () => {
  const branch = 'release/%{count}'
  expect(landingConfirmation('en', { branch, ahead: 1 })).toEqual({
    title: 'Land onto base?',
    label: 'Land onto release/%{count}',
    description:
      'Rebase this checkout onto release/%{count} and fast-forward release/%{count} to the result — 1 commit lands on the branch.',
  })
  expect(landingConfirmation('en', { branch, ahead: 12 }).description).toContain(
    '12 commits land on the branch',
  )
  expect(landingConfirmation('ja', { branch, ahead: 2 }).description).toContain('2 件のコミット')
  expect(landingConfirmation('zh-CN', { branch, ahead: 1 }).label).toBe('合入 release/%{count}')
})

function view(phase: LandingView['phase'], job?: Partial<LandingJob>): LandingView {
  return { phase, job: job ? (job as LandingJob) : null, error: null }
}

test('landing progress shows the queue position and resolved base, and yields to terminal feedback', () => {
  expect(landingProgress('en', view('known'))).toBeNull()
  expect(landingProgress('en', view('submitting'))).toBe('Requesting landing…')
  expect(landingProgress('en', view('known', { state: 'queued', position: 1 }))).toBe(
    'Queued · next',
  )
  expect(landingProgress('zh-CN', view('known', { state: 'queued', position: 3 }))).toBe(
    '排队中 · 第 3 位',
  )
  expect(landingProgress('en', view('canceling', { state: 'queued', position: 3 }))).toBe(
    'Canceling queued landing…',
  )
  expect(landingProgress('en', view('known', { state: 'running' }))).toBe('Landing…')
  expect(landingProgress('ja', view('known', { state: 'running', base: 'dev' }))).toBe(
    'dev に取り込み中…',
  )
  expect(
    landingProgress('en', { ...view('unavailable', { state: 'running' }), error: 'detail' }),
  ).toBe('Landing status unavailable')
  for (const state of ['finished', 'canceled'] as const)
    expect(landingProgress('en', view('known', { state }))).toBeNull()
})

import { desktopText, type DesktopLocale } from './desktop-language'
import { landingProgress } from './git-landing-labels'
import type { LandingJob, LandOutcome, Message } from '@waku/client'

export function landingMessage(id: string, content: string, notice?: Message['notice']): Message {
  return {
    id,
    turn_id: null,
    role: 'system',
    content,
    notice,
    created_at: Math.floor(Date.now() / 1000),
    streaming: false,
  }
}

export function landingOutcomeMessage(id: string, outcome: LandOutcome, locale: DesktopLocale = 'en') {
  if ('landed' in outcome)
    return landingMessage(id, desktopText(locale, 'git_panel.landed', { base: outcome.landed.base }), {
      type: 'landed',
      ...outcome.landed,
    })
  if ('alreadyLanded' in outcome)
    return landingMessage(id, desktopText(locale, 'git_panel.already_landed', { base: outcome.alreadyLanded.base }))
  return landingMessage(
    id,
    desktopText(locale, 'git_panel.land_conflict_description', { base: outcome.conflict.base }),
  )
}

export function landingJobMessage(job: LandingJob, locale: DesktopLocale = 'en') {
  const progress = landingProgress(locale, { job, phase: 'known', error: null })
  if (progress) return landingMessage(job.id, progress)
  if (job.state === 'canceled') return landingMessage(job.id, desktopText(locale, 'git_panel.land_canceled'))
  if (job.result?.type === 'failed') return landingMessage(job.id, job.result.message)
  if (job.result?.type === 'land') return landingOutcomeMessage(job.id, job.result.outcome, locale)
  return null
}

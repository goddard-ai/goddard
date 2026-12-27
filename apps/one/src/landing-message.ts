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

export function landingOutcomeMessage(id: string, outcome: LandOutcome) {
  if ('landed' in outcome)
    return landingMessage(id, 'Landed on ' + outcome.landed.base, {
      type: 'landed',
      ...outcome.landed,
    })
  if ('alreadyLanded' in outcome)
    return landingMessage(id, outcome.alreadyLanded.base + ' already contains every commit here')
  return landingMessage(
    id,
    'Landing onto ' +
      outcome.conflict.base +
      ' stopped midway — the conflicts are still in the working tree.',
  )
}

export function landingJobMessage(job: LandingJob) {
  if (job.state === 'queued')
    return landingMessage(
      job.id,
      job.position === 1 ? 'Queued · next' : 'Queued · #' + (job.position ?? 1),
    )
  if (job.state === 'running')
    return landingMessage(job.id, job.base ? 'Landing onto ' + job.base + '…' : 'Landing…')
  if (job.state === 'canceled') return landingMessage(job.id, 'Landing canceled')
  if (job.result?.type === 'failed') return landingMessage(job.id, job.result.message)
  if (job.result?.type === 'land') return landingOutcomeMessage(job.id, job.result.outcome)
  return null
}

import type { BossState } from '@waku/client'
import { desktopText, type DesktopLocale } from './desktop-language'

export type Assignment = {
  plan?: { sessionId: string; title: string }
  persona?: string
  buckets: string
  integrations: string
  delegate: boolean
  computer: boolean
  authority: boolean
}

// Keep plan documents and persona prompts out of the observable header state.
export function assignmentLookup(state: BossState) {
  const personas = new Map((state.personas ?? []).map(({ id, name }) => [id, name]))
  const plans = new Map(
    (state.planning ?? []).map(({ id, sessionId, idea }) => [id, { sessionId, title: idea }]),
  )
  return (employee: BossState['employees'][number]): Assignment | undefined => {
    const { personaId, permissions } = employee
    const persona =
      personaId !== state.personaId && personaId !== state.employeePersonaId
        ? personas.get(personaId)
        : undefined
    const planId = employee.planBinding?.planId ?? employee.planId
    const plan = planId ? plans.get(planId) : undefined
    const buckets = permissions?.bucketIds?.join(', ') ?? ''
    const integrations = permissions?.integrationIds?.join(', ') ?? ''
    const delegate = !!permissions?.summonEmployees
    const computer = !!permissions?.computerUse
    const authority = !!employee.bossAuthority
    if (!plan && !persona && !buckets && !integrations && !delegate && !computer && !authority)
      return
    return { plan, persona, buckets, integrations, delegate, computer, authority }
  }
}

export function accessSummary(locale: DesktopLocale, assignment: Assignment) {
  const { buckets, integrations, delegate, computer, authority } = assignment
  return [
    buckets && desktopText(locale, 'boss.detail_buckets') + ': ' + buckets,
    integrations && desktopText(locale, 'boss.detail_integrations') + ': ' + integrations,
    delegate && desktopText(locale, 'boss.delegate'),
    computer && desktopText(locale, 'boss.computer'),
    authority && desktopText(locale, 'boss.authority'),
  ]
    .filter(Boolean)
    .join('\n')
}

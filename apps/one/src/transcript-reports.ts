import type { ReportTrigger } from '@waku/client'
import { desktopText, type DesktopLocale } from './desktop-language'
import type { TranscriptRow } from './transcript-rows'

export type ReportRow = {
  kind: 'report'
  key: string
  turnId?: string | null
  entryId: string
  first: boolean
  reports: ReportTrigger[]
}

// Opening completions also absorb later finishes in the same turn. Other
// accepted reports form runs separated by visible messages or activity.
export function groupReports(rows: TranscriptRow[]): TranscriptRow[] {
  const finishes = new Set<string>()
  let present = false
  for (const row of rows) {
    if (row.kind !== 'message' || !row.message.hidden) continue
    present = true
    const { turn_id, report_trigger: report } = row.message
    if (turn_id && report?.boundary === 'opening' && report.kind === 'finished')
      finishes.add(turn_id)
  }
  if (!present) return rows
  const openings = new Map<string, ReportRow>()
  const seen = new Set<string>()
  const result: TranscriptRow[] = []
  let run: ReportRow | undefined
  for (const row of rows) {
    if (row.kind !== 'message' || !row.message.hidden) {
      run = undefined
      result.push(row)
      continue
    }
    const { turn_id: turnId, report_trigger: report } = row.message
    if (
      !report ||
      typeof report.eventId !== 'string' ||
      !Object.hasOwn(labels, report.kind) ||
      typeof report.employeeName !== 'string' ||
      typeof report.jobTitle !== 'string' ||
      seen.has(report.eventId)
    )
      continue
    seen.add(report.eventId)
    const opening = report.boundary === 'opening'
    const joined = turnId && finishes.has(turnId) && report.kind === 'finished'
    const owner = turnId ?? row.message.id
    let group = opening || joined ? openings.get(owner) : run
    if (!group) {
      // Restore through the same message ID as the daemon's paged history.
      group = {
        kind: 'report',
        key: 'message-' + row.message.id,
        entryId: row.message.id,
        first: result.length === 0,
        turnId,
        reports: [],
      }
      result.push(group)
    }
    group.reports.push(report)
    if (opening || joined) openings.set(owner, group)
    if (opening) run = undefined
    else if (!joined) run = group
  }
  return result
}

const labels = {
  finished: 'boss.trigger_finished',
  failed: 'boss.trigger_failed',
  blocker: 'boss.trigger_blocker',
  finishedWithBlocker: 'boss.trigger_finished_blocker',
  interrupted: 'boss.trigger_interrupted',
  planFinalized: 'boss.trigger_plan_finalized',
} as const

export function reportLabel(locale: DesktopLocale, report: ReportTrigger, duringTurn: boolean) {
  const name =
    report.employeeName ||
    desktopText(
      locale,
      report.kind === 'planFinalized' ? 'boss.trigger_plan' : 'boss.trigger_employee',
    )
  const label = desktopText(locale, labels[report.kind], { name })
  return duringTurn ? desktopText(locale, 'boss.trigger_during_turn', { label }) : label
}

export function reportSummary(locale: DesktopLocale, reports: ReportTrigger[]) {
  const count = reports.length
  if (new Set(reports.map((r) => r.employee)).size === count) {
    if (reports.every((r) => r.kind === 'finished'))
      return desktopText(locale, 'boss.trigger_employees_finished', { count })
    if (reports.every((r) => r.kind === 'failed'))
      return desktopText(locale, 'boss.trigger_employees_failed', { count })
    if (reports.every((r) => r.kind === 'planFinalized'))
      return desktopText(locale, 'boss.trigger_plans_finalized', { count })
  }
  const failed = reports.filter((r) => r.kind === 'failed').length
  const blockers = reports.filter(
    (r) => r.kind === 'blocker' || r.kind === 'finishedWithBlocker',
  ).length
  const parts = [desktopText(locale, 'boss.trigger_updates', { count })]
  if (failed) parts.push(desktopText(locale, 'boss.trigger_updates_failed', { count: failed }))
  if (blockers)
    parts.push(
      desktopText(
        locale,
        blockers === 1 ? 'boss.trigger_updates_blocker_one' : 'boss.trigger_updates_blocker_many',
        { count: blockers },
      ),
    )
  return parts.join(' · ')
}

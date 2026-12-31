import type { Automation, AutomationInput, AutomationSchedule, AutomationWorkspace, ProviderKind } from '@waku/client'
import { providers } from './sidebar-model-detail'
import { desktopText, type DesktopLocale } from './desktop-language'

export type AutomationDraft = {
  name: string
  prompt: string
  provider: ProviderKind
  model: string
  projectPath: string | null
  workspace: AutomationWorkspace
  baseBranch: string
  sessionId: string | null
  preset: AutomationSchedule['kind'] | 'webhook'
  time: string
  dayOfWeek: number
  cron: string
  timezone: string
  enabled: boolean
  precheck: string
  timeout: string
  graceMinutes: string
  reuseSession: boolean
}

function clock(schedule: Exclude<AutomationSchedule, { kind: 'cron' }>) {
  const hours = schedule.kind === 'hourly' ? '' : String(schedule.hour).padStart(2, '0')
  return hours + ':' + String(schedule.minute).padStart(2, '0')
}

export function automationDraft(
  provider: ProviderKind,
  projectPath: string | null,
  existing?: Automation,
): AutomationDraft {
  const schedule = existing?.schedule
  return {
    name: existing?.name ?? '',
    prompt: existing?.prompt ?? '',
    provider: existing?.provider ?? provider,
    model: existing?.model ?? '',
    projectPath: existing?.projectPath ?? projectPath,
    workspace: existing?.workspace ?? 'local',
    baseBranch: existing?.baseBranch ?? '',
    sessionId: existing?.sessionId ?? null,
    preset: schedule?.kind ?? (existing?.webhookSecret != null ? 'webhook' : 'daily'),
    time: schedule && schedule.kind !== 'cron' ? clock(schedule) : '',
    dayOfWeek: schedule?.kind === 'weekly' ? schedule.dayOfWeek : 5,
    cron: schedule?.kind === 'cron' ? schedule.expression : '',
    timezone: existing?.timezone ?? '',
    enabled: existing?.enabled ?? true,
    precheck: existing?.precheck?.command ?? '',
    timeout: existing?.precheck?.timeoutSeconds.toString() ?? '',
    graceMinutes: existing?.missedRunGraceMinutes?.toString() ?? '',
    reuseSession: existing?.reuseSession ?? false,
  }
}

function unsigned(text: string, max: number) {
  const value = text.trim()
  if (!/^\+?\d+$/.test(value)) return null
  const number = Number(value)
  return number <= max ? number : null
}

function parseSchedule(draft: AutomationDraft): AutomationSchedule | null {
  const kind = draft.preset
  if (kind === 'webhook') return null
  if (kind === 'cron') {
    const expression = draft.cron.trim()
    return expression ? { kind, expression } : null
  }
  // The desktop accepts :MM as midnight plus MM, and ignores an explicit
  // hour for Hourly only after checking that it is a valid clock time.
  const parts = draft.time.trim().split(':')
  if (parts.length !== 2) return null
  const hour = unsigned(parts[0] || '0', 23)
  const minute = unsigned(parts[1]!, 59)
  if (hour === null || minute === null) return null
  if (kind === 'hourly') return { kind, minute }
  if (kind === 'weekly') return { kind, dayOfWeek: draft.dayOfWeek, hour, minute }
  return { kind, hour, minute }
}

export function validateAutomation(
  draft: AutomationDraft,
  id: string | null,
  locale: DesktopLocale,
): { input: AutomationInput } | { error: string } {
  const name = draft.name.trim()
  const prompt = draft.prompt.trim()
  if (!name) return { error: desktopText(locale, 'automations.error_name_required') }
  if (!prompt) return { error: desktopText(locale, 'automations.error_prompt_required') }
  const schedule = parseSchedule(draft)
  if (!schedule && draft.preset !== 'webhook')
    return { error: desktopText(locale, 'automations.error_schedule_invalid') }
  if (!draft.projectPath) return { error: desktopText(locale, 'automations.error_project_required') }
  if (draft.workspace === 'existing' && !draft.sessionId)
    return { error: desktopText(locale, 'automations.error_session_required') }
  const command = draft.precheck.trim()
  return {
    input: {
      id, name, prompt,
      provider: draft.provider,
      model: draft.model.trim() || null,
      projectPath: draft.projectPath,
      workspace: draft.workspace,
      baseBranch: draft.baseBranch.trim() || null,
      sessionId: draft.sessionId,
      schedule,
      webhook: draft.preset === 'webhook',
      timezone: draft.timezone.trim() || null,
      enabled: draft.enabled,
      precheck: command ? { command, timeoutSeconds: unsigned(draft.timeout, Number.MAX_SAFE_INTEGER) ?? 60 } : null,
      missedRunGraceMinutes: unsigned(draft.graceMinutes, 0xffffffff),
      reuseSession: draft.reuseSession,
    },
  }
}

const weekdays = [
  'automations.weekday_sun', 'automations.weekday_mon', 'automations.weekday_tue',
  'automations.weekday_wed', 'automations.weekday_thu', 'automations.weekday_fri',
  'automations.weekday_sat',
] as const

export function triggerLabel(automation: Automation, locale: DesktopLocale) {
  const { schedule, timezone } = automation
  if (!schedule) return desktopText(locale,
    automation.webhookSecret != null ? 'automations.trigger_webhook' : 'automations.schedule_none')
  const zone = timezone?.trim() ? ' · ' + timezone : ''
  if (schedule.kind === 'cron')
    return desktopText(locale, 'automations.schedule_cron', { expression: schedule.expression }) + zone
  if (schedule.kind === 'hourly')
    return desktopText(locale, 'automations.schedule_hourly', { minute: schedule.minute }) + zone
  const time = clock(schedule)
  if (schedule.kind === 'weekly') {
    const day = desktopText(locale, weekdays[schedule.dayOfWeek] ?? 'automations.weekday_sat')
    return desktopText(locale, 'automations.schedule_weekly', { day, time }) + zone
  }
  return desktopText(locale, schedule.kind === 'daily' ? 'automations.schedule_daily' : 'automations.schedule_weekdays', { time }) + zone
}

// A schedule stores one model ID per provider, without effort or speed variants.
export function automationModelChoices(
  models: ReadonlyMap<ProviderKind, readonly { id: string; name: string }[]>,
  selected: ProviderKind,
  query: string,
  locale: DesktopLocale,
) {
  const available = new Map(models)
  if (!available.has(selected)) available.set(selected, [])
  const words = query.toLowerCase().trim().split(/\s+/)
  return [...available].flatMap(([provider, rows]) => {
    const choices = new Map([['', desktopText(locale, 'automations.model_default')]])
    for (const model of rows) if (!choices.has(model.id)) choices.set(model.id, model.name || model.id)
    const subtitle = providers[provider].name
    return [...choices].flatMap(([model, label]) => {
      const text = [label, subtitle, model].join(' ').toLowerCase()
      if (!words.every(word => text.includes(word))) return []
      return [{ key: JSON.stringify([provider, model]), label, subtitle, target: { provider, model } }]
    })
  })
}

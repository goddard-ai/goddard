import type { EnvironmentOption } from './execution-environment'
import {
  browserComposerPreferenceStorage,
  sameSessionRuntimeOptions,
  type AgentSession,
} from '@waku/client'
import { desktopText, type DesktopLocale } from './desktop-language'
import type { CompactTarget } from './compact-context'
import { effortLocked } from './model-settings'
import { retireWorkspace } from './workspace-use'

export type AccessMode = AgentSession['runtime_mode']
const modes = [
  ['ask', 'supervised', 'lock'],
  ['autoAcceptEdits', 'auto_accept_edits', 'pencil'],
  ['auto', 'auto', 'sparkle'],
  ['fullAccess', 'full_access', 'lock-open'],
] as const

export function accessOptions(locale: DesktopLocale, current: AccessMode) {
  return modes.map(([value, key, icon]) => ({
    kind: 'access' as const,
    value,
    icon,
    selected: current === value,
    label: desktopText(locale, `mode.${key}`),
    description: desktopText(locale, `mode.${key}_description`),
  }))
}
export type AccessOption = ReturnType<typeof accessOptions>[number]

export function accessMenu(
  locale: DesktopLocale,
  mode: AccessMode,
  environments: EnvironmentOption[],
  busy: boolean,
) {
  const modes = accessOptions(locale, mode)
  const selected = modes.find((option) => option.selected)!
  const environment = environments.find((option) => option.selected && option.value !== 'local')
  return {
    label: selected.label,
    icon: environment?.icon ?? selected.icon,
    environmentLabel: environment?.label,
    modes: modes.map((row) => ({ ...row, disabled: busy })),
    environments,
  }
}

function parseMode(value: unknown) {
  if (value === 'plan') return 'ask'
  return modes.find(([mode]) => mode === value)?.[0]
}

export function accessDefaults(raw: unknown) {
  const saved = raw as {
    last_runtime_mode?: unknown
    project_runtime_modes?: unknown
    full_access_acknowledged?: unknown
  } | null
  const projects = new Map<string, AccessMode>()
  const entries = saved?.project_runtime_modes
  if (entries && typeof entries === 'object' && !Array.isArray(entries))
    for (const [id, value] of Object.entries(entries)) {
      const mode = parseMode(value)
      if (mode) projects.set(id, mode)
    }
  return {
    last: parseMode(saved?.last_runtime_mode),
    projects,
    acknowledged: saved?.full_access_acknowledged === true,
  }
}

type Defaults = ReturnType<typeof accessDefaults>
const imported = new Map<string, Defaults>()
export function importAccessDefaults(scope: string, legacy: unknown) {
  imported.set(scope, accessDefaults(legacy))
}

export function accessPreferences(
  scope: string | null,
  storage = browserComposerPreferenceStorage(),
) {
  const key = 'one.access.' + scope
  const legacy = scope ? imported.get(scope) : undefined
  let saved = accessDefaults(null)
  try {
    if (scope) saved = accessDefaults(JSON.parse(storage?.getItem(key) ?? 'null'))
  } catch {}
  const acknowledged = saved.acknowledged || !!legacy?.acknowledged
  return {
    acknowledged,
    initial(project: string): AccessMode {
      const mode =
        saved.projects.get(project) ??
        legacy?.projects.get(project) ??
        saved.last ??
        legacy?.last ??
        'autoAcceptEdits'
      return mode === 'fullAccess' && !acknowledged ? 'autoAcceptEdits' : mode
    },
    remember(project: string, mode: AccessMode, confirmed: boolean) {
      if (!scope || !storage || (mode === 'fullAccess' && !acknowledged && !confirmed)) return
      saved.projects.set(project, mode)
      storage.setItem(
        key,
        JSON.stringify({
          last_runtime_mode: mode,
          project_runtime_modes: Object.fromEntries(saved.projects),
          full_access_acknowledged: acknowledged || (mode === 'fullAccess' && confirmed),
        }),
      )
    },
  }
}

// Reserve the session through the configuration write so a concurrent send
// cannot race retirement of the provider's old permission mode.
export async function changeAccess(target: CompactTarget, mode: AccessMode) {
  const { task, client, saveModelOptions } = target
  const valid = () => client.connected && target.current()
  if (!saveModelOptions || !valid() || effortLocked(task.status)) return false
  if (target.draft) {
    await saveModelOptions({ ...task, runtime_mode: mode })
    return true
  }
  let applied = false
  const reserved = await retireWorkspace([task.id], async () => {
    if (!valid()) return
    const attached = await client.request({ type: 'attachSession' }, task.id)
    if (!valid()) return
    if (attached.type !== 'sessionRuntime') throw new Error('Could not check the current runtime.')
    const result = await client.request({ type: 'hydrateSession', sessionId: task.id })
    if (!valid()) return
    const session = result.type === 'session' && result.session
    if (
      !session ||
      session.id !== task.id ||
      session.project_id !== task.project_id ||
      session.archived_at != null ||
      effortLocked(session.status) ||
      !sameSessionRuntimeOptions(task, session)
    )
      throw new Error('Task settings changed. Try choosing the access mode again.')
    if (attached.runtimeId && session.runtime_mode !== mode) {
      const closed = await client.request({ type: 'closeSession' }, session.id, attached.runtimeId)
      if (!valid()) return
      if (closed.type !== 'ack') throw new Error('Could not close the previous task runtime.')
    }
    await saveModelOptions({ ...session, runtime_mode: mode })
    applied = true
  })
  if (!reserved)
    throw new Error('Wait for the current task operation to finish before changing access.')
  return applied
}

import {
  browserComposerPreferenceStorage,
  taskEnvironment,
  type AgentSession,
  type ProviderKind,
  type WakuClient,
} from '@waku/client'
import { desktopText, type DesktopLocale } from './desktop-language'
import { providers } from './sidebar-model-detail'

export type Environment = NonNullable<AgentSession['environment']>
export type EnvironmentSettings = {
  sandbox_experiment_enabled?: boolean
  sandbox_default_enabled?: boolean
}
const sandbox = new Set<ProviderKind>([
  'codex',
  'claude',
  'amp',
  'cursor',
  'devin',
  'droid',
  'fx',
  'goose',
  'grok',
  'kimi',
  'ohMyPi',
  'pi',
])
const cloud = new Set<ProviderKind>(['claude', 'codex', 'copilot', 'cursor', 'devin', 'droid'])
export function supportsRouteEnvironment(task: AgentSession, provider: ProviderKind) {
  const environment = taskEnvironment(task)
  return environment === 'cloud' ? cloud.has(provider) : environment !== 'sandbox' || sandbox.has(provider)
}
const remembered = new Map<string, Environment>()

export function importEnvironment(scope: string, raw: unknown) {
  const saved = raw as { last_environment?: unknown; last_sandboxed?: unknown } | null
  const last = saved?.last_environment
  remembered.set(
    scope,
    last === 'cloud'
      ? 'cloud'
      : last === 'sandbox' || saved?.last_sandboxed === true
        ? 'sandbox'
        : 'local',
  )
}
export function rememberEnvironment(scope: string | null, value: Environment) {
  if (!scope) return
  remembered.set(scope, value)
  browserComposerPreferenceStorage()?.setItem('one.environment.' + scope, value)
}
export function lastEnvironment(scope: string | null): Environment {
  if (!scope) return 'local'
  try {
    const saved = browserComposerPreferenceStorage()?.getItem('one.environment.' + scope)
    if (saved === 'cloud' || saved === 'sandbox' || saved === 'local') return saved
  } catch {}
  return remembered.get(scope) ?? 'local'
}

export function draftEnvironment(
  task: AgentSession,
  settings: EnvironmentSettings,
  last: Environment,
): Environment {
  if (task.environment != null || task.sandboxed) return taskEnvironment(task)
  if (!settings.sandbox_experiment_enabled) return 'local'
  if (settings.sandbox_default_enabled) return 'sandbox'
  return last === 'cloud' && !cloud.has(task.provider) ? 'local' : last
}

export async function resolveDraftEnvironment(
  client: WakuClient,
  task: AgentSession,
  scope: string | null,
) {
  const response = await client.request({ type: 'getSettings' })
  if (response.type !== 'settings') throw new Error('Could not verify the task environment.')
  const environment = draftEnvironment(task, response.settings, lastEnvironment(scope))
  if (environment !== 'local' && !response.settings.sandbox_experiment_enabled)
    throw new Error('The environment experiment is off. Check the task environment before sending.')
  if (environment === 'cloud' && !cloud.has(task.provider))
    throw new Error('Choose a provider that supports cloud tasks or change the environment.')
  return { ...task, environment, sandboxed: false }
}

export type EnvironmentOption = {
  kind: 'environment'
  value: Environment
  icon: 'laptop' | 'container' | 'cloud-upload'
  label: string
  description: string
  selected: boolean
  disabled: boolean
}
export function environmentOptions(
  locale: DesktopLocale,
  task: AgentSession,
  draft: boolean,
  settings: EnvironmentSettings,
  last: Environment,
): EnvironmentOption[] {
  if (!settings.sandbox_experiment_enabled) return []
  const current = draft ? draftEnvironment(task, settings, last) : taskEnvironment(task)
  const disabled =
    !draft ||
    task.detail_loaded === false ||
    !!task.messages.length ||
    !!task.turns.length ||
    !!task.provider_cursor
  const provider = providers[task.provider].name
  const rows: EnvironmentOption[] = [
    {
      kind: 'environment',
      value: 'local',
      icon: 'laptop',
      label: desktopText(locale, 'sandbox.this_mac'),
      description: desktopText(locale, 'sandbox.this_mac_description'),
      selected: current === 'local',
      disabled,
    },
    {
      kind: 'environment',
      value: 'sandbox',
      icon: 'container',
      label: desktopText(locale, 'sandbox.sandbox_vm'),
      description: sandbox.has(task.provider)
        ? desktopText(locale, 'sandbox.sandbox_vm_description')
        : desktopText(locale, 'sandbox.sandbox_vm_unsupported', { provider }),
      selected: current === 'sandbox',
      disabled,
    },
  ]
  if (cloud.has(task.provider))
    rows.push({
      kind: 'environment',
      value: 'cloud',
      icon: 'cloud-upload',
      label: desktopText(locale, 'sandbox.provider_cloud', { provider }),
      description: desktopText(locale, 'sandbox.provider_cloud_description', { provider }),
      selected: current === 'cloud',
      disabled,
    })
  return rows
}

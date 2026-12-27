import {
  draftEnvironment,
  environmentOptions,
  rememberEnvironment,
  lastEnvironment,
  type EnvironmentSettings,
} from './execution-environment'
import { AgentPresetMenu } from './agent-preset-menu'
import { agentPresetMenu } from './agent-presets'
import { AccessPicker } from './access-picker'
import { changeAccess } from './access-mode'
import { DesktopLanguage } from './desktop-language'
import { KeyboardChoicePicker } from './workspace-keyboard-picker'
import { effortOptions } from './workspace-keyboard'
import { favoriteCycleOptions } from './favorite-cycle'
import { sessionProviderLocked, type ProviderKind } from '@waku/client'
import { favoriteCatalog, sidebarProviderModels } from './sidebar-model-detail'
import type { CompactTarget } from './compact-context'
import { chooseEffort, effortLocked, providerCatalog, selectedModel } from './model-settings'
import type { AgentSession, ProviderModel, ProviderAgentPreset, WakuClient } from '@waku/client'
import { createContext, useContext, useEffect, useLayoutEffect, useRef, useState } from 'react'
import {
  DesktopFavorites,
  type ModelFavorite,
  favoriteKeys,
  modelKey,
  resolveFavorite,
} from './model-favorites'
import { desktopShortcutProfile } from './desktop-shortcuts.macos'
import styles from './model-options.style'

type Patch = Pick<
  AgentSession,
  | 'environment'
  | 'sandboxed'
  | 'runtime_mode'
  | 'model'
  | 'reasoning_effort'
  | 'service_tier'
  | 'context_window'
  | 'provider'
  | 'agent_preset'
  | 'auto_route'
  | 'route_decision'
>

export const ComposerModelControls = createContext<React.ReactNode>(null)

type Options = {
  client: WakuClient | null
  task: AgentSession
  disabled: boolean
  target?: CompactTarget | null
  accessScope: string | null
  transcriptReady?: boolean
  liveStatus?: AgentSession['status']
  terminalFocused?: () => boolean
  onChange?: (patch: Partial<Patch>) => Promise<void>
}

export function ModelOptions({
  children,
  client,
  task,
  disabled,
  target,
  accessScope,
  transcriptReady,
  liveStatus,
  terminalFocused,
  onChange,
}: Options & { children: React.ReactNode }) {
  const locale = useContext(DesktopLanguage)
  const [catalog, setCatalog] = useState<{
    client: WakuClient
    provider: AgentSession['provider']
    presets: ProviderAgentPreset[]
    models: ProviderModel[]
  }>()
  const activeCatalog =
    catalog?.client === client && catalog.provider === task.provider ? catalog : undefined
  const models = activeCatalog?.models ?? []
  const [refresh, setRefresh] = useState(0)
  const keyboardOnly = !onChange
  const [error, setError] = useState<string | null>(null)
  const [saving, setSaving] = useState(false)
  useEffect(() => {
    let active = true
    setCatalog((previous) =>
      previous?.client === client && previous.provider === task.provider ? previous : undefined,
    )
    setError(null)
    if (!client) return
    const lookup = keyboardOnly
      ? sidebarProviderModels(client, task.provider, () => active).then((models) => ({
          models,
          agent_presets: [],
        }))
      : providerCatalog(client, task.provider)
    void lookup
      .then(({ models, agent_presets }) => {
        if (active)
          setCatalog({ client, provider: task.provider, models, presets: agent_presets ?? [] })
      })
      .catch((cause) => {
        if (active && !keyboardOnly)
          setError(cause instanceof Error ? cause.message : 'Could not load models.')
      })
    return () => {
      active = false
    }
  }, [client, task.provider, keyboardOnly, refresh])

  const draft = target === undefined || !!target?.draft
  const [environmentState, setEnvironmentState] = useState<{
    client: WakuClient
    scope: string | null
    settings: EnvironmentSettings
    last: NonNullable<AgentSession['environment']>
  }>()
  useEffect(() => {
    if (!client?.connected) return
    let active = true
    const last = lastEnvironment(accessScope)
    void client
      .request({ type: 'getSettings' })
      .then((result) => {
        if (active && result.type === 'settings')
          setEnvironmentState({
            client,
            scope: accessScope,
            settings: {
              sandbox_experiment_enabled: result.settings.sandbox_experiment_enabled,
              sandbox_default_enabled: result.settings.sandbox_default_enabled,
            },
            last,
          })
      })
      .catch(() => {
        if (active) setEnvironmentState(undefined)
      })
    return () => {
      active = false
    }
  }, [client, client?.connected, accessScope, task.id])
  const environments =
    environmentState?.client === client && environmentState.scope === accessScope
      ? environmentOptions(locale, task, draft, environmentState.settings, environmentState.last)
      : []

  // Pin the initial selection to this draft. A later pick in another
  // project must not move an already open draft onto another host.
  const seedEnvironment = useRef(onChange)
  useLayoutEffect(() => {
    seedEnvironment.current = onChange
  })
  useEffect(() => {
    if (
      !draft ||
      disabled ||
      !accessScope ||
      task.environment != null ||
      task.sandboxed ||
      environmentState?.client !== client ||
      environmentState.scope !== accessScope
    )
      return
    const environment = draftEnvironment(task, environmentState.settings, environmentState.last)
    void seedEnvironment
      .current?.({ environment, sandboxed: false })
      .catch((cause) =>
        setError(cause instanceof Error ? cause.message : 'Could not set the draft environment.'),
      )
  }, [
    draft,
    disabled,
    accessScope,
    client,
    task.id,
    task.provider,
    task.environment,
    task.sandboxed,
    environmentState,
  ])

  const model = selectedModel(models, task)
  async function update(patch: Partial<Patch>, keyboard = false) {
    if (saving) return
    setSaving(true)
    setError(null)
    try {
      if (keyboard && target) await chooseEffort(target, patch.reasoning_effort ?? null)
      else await onChange?.(patch)
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : 'Could not change model settings.')
    } finally {
      setSaving(false)
    }
  }
  const efforts = effortOptions(locale, task, models)
  const locked = effortLocked(task.status) || (liveStatus !== undefined && effortLocked(liveStatus))
  const { slots, windows, recent } = useContext(DesktopFavorites)
  const providerLocked = !!target && !target.draft && sessionProviderLocked(task)
  const [catalogs, setCatalogs] = useState<{
    client: WakuClient
    hints: Map<number, string>
    values: Map<ProviderKind, Awaited<ReturnType<typeof favoriteCatalog>>>
  }>()
  const cycleEnabled =
    !!(slots.length || recent.length) &&
    !disabled &&
    !locked &&
    target !== null &&
    client?.connected
  useEffect(() => {
    setCatalogs(undefined)
    if (!cycleEnabled || !client) return
    let active = true
    const kinds = new Set<ProviderKind>()
    for (const item of [...slots, ...recent])
      if (item && item !== 'auto' && (!providerLocked || item.provider === task.provider))
        kinds.add(item.provider)
    const values = new Map<ProviderKind, Awaited<ReturnType<typeof favoriteCatalog>>>()
    const hints = favoriteKeys(desktopShortcutProfile()).hints
    for (const provider of kinds) {
      void favoriteCatalog(client, provider, () => active)
        .then(
          (catalog) => {
            if (active) values.set(provider, catalog)
          },
          () => {
            /* A failed probe must not hide other providers. */
          },
        )
        .then(() => {
          if (active) setCatalogs({ client, values: new Map(values), hints })
        })
    }
    return () => {
      active = false
    }
  }, [cycleEnabled, slots, recent, task.provider, providerLocked, client])
  const pickFavorite = useRef<((item: ModelFavorite, fillDefault: boolean) => void) | null>(null)
  const latest = useRef({ target, onChange, terminalFocused, saving })
  useLayoutEffect(() => {
    latest.current = { target, onChange, terminalFocused, saving }
  })
  useLayoutEffect(() => {
    if (!cycleEnabled || !client) return
    const profile = favoriteKeys(desktopShortcutProfile())
    let mounted = true
    let pending = false
    function down(raw: Event) {
      const event = raw as KeyboardEvent
      if (!slots.length) return
      if (
        event.defaultPrevented ||
        event.isComposing ||
        latest.current.terminalFocused?.() ||
        !client?.connected ||
        latest.current.saving ||
        pending
      ) {
        profile.reset()
        return
      }
      const slot = profile.match(event)
      if (slot === null || (slot !== 'prefix' && !slots[slot])) return
      if (
        document.querySelector(
          '[role="dialog"], [role="alertdialog"], [role="menu"], [role="listbox"]',
        )
      ) {
        profile.reset()
        return
      }
      event.preventDefault()
      event.stopImmediatePropagation()
      if (slot === 'prefix') return
      const favorite = slots[slot]
      if (!favorite) return
      if (favorite === 'auto') {
        setError('Automatic model routing is unavailable in this preview.')
        return
      }
      pickFavorite.current?.(favorite, true)
    }
    pickFavorite.current = (favorite, fillDefault) => {
      const owner = latest.current.target
      if (pending || latest.current.saving || latest.current.terminalFocused?.() || owner === null)
        return
      const current = () => mounted && (owner === undefined || !!owner?.current())
      pending = true
      setSaving(true)
      setError(null)
      void resolveFavorite(
        client,
        task,
        owner?.draft ?? true,
        favorite,
        windows,
        current,
        fillDefault,
      )
        .then(async (result) => {
          if (!result || !current() || !client?.connected) return
          const { latest: session, patch } = result
          if (session.model)
            windows.set(modelKey(session.provider, session.model), session.context_window ?? null)
          if (owner?.saveModelOptions) await owner.saveModelOptions({ ...session, ...patch })
          else if (!owner) await latest.current.onChange?.(patch)
        })
        .catch((cause) => {
          if (current())
            setError(
              cause instanceof Error ? cause.message : 'Could not choose the favorite model.',
            )
        })
        .finally(() => {
          pending = false
          if (mounted) setSaving(false)
        })
    }
    document.addEventListener('keydown', down, true)
    window.addEventListener('blur', profile.reset)
    return () => {
      pickFavorite.current = null
      mounted = false
      document.removeEventListener('keydown', down, true)
      window.removeEventListener('blur', profile.reset)
      if (pending) {
        pending = false
        setSaving(false)
      }
    }
  }, [
    slots,
    cycleEnabled,
    windows,
    client,
    task.id,
    task.provider,
    task.model,
    task.reasoning_effort,
    task.service_tier,
    task.context_window,
    task.runtime_mode,
    task.agent_preset,
    task.auto_route,
    task.project_id,
    disabled,
    locked,
    target === null,
  ])
  const choices =
    cycleEnabled && catalogs?.client === client
      ? favoriteCycleOptions(
          locale,
          task,
          providerLocked,
          slots,
          recent,
          catalogs.values,
          catalogs.hints,
        )
      : []
  const presetMenu =
    draft && onChange && !locked
      ? agentPresetMenu(locale, task, activeCatalog?.presets ?? [])
      : undefined
  const preset = presetMenu && (
    <AgentPresetMenu
      menu={presetMenu}
      disabled={disabled || saving || !client?.connected}
      refresh={() => setRefresh((version) => version + 1)}
      choose={(id) => {
        if (
          disabled ||
          saving ||
          !client?.connected ||
          task.agent_preset === id ||
          !presetMenu.rows.some((row) => row.id === id)
        )
          return
        void update({ agent_preset: id })
      }}
    />
  )
  const access = (
    <AccessPicker
      key={JSON.stringify([accessScope, task.id, task.runtime_mode, locked])}
      showChip={task.detail_loaded !== false || !!transcriptReady}
      environments={environments}
      chooseEnvironment={(value) => {
        if (
          !draft ||
          !onChange ||
          saving ||
          locked ||
          !client?.connected ||
          !environments.some((row) => row.value === value && !row.disabled)
        )
          return
        setSaving(true)
        setError(null)
        void onChange({ environment: value, sandboxed: false })
          .then(() => rememberEnvironment(accessScope, value))
          .catch((cause) =>
            setError(cause instanceof Error ? cause.message : 'Could not change the environment.'),
          )
          .finally(() => setSaving(false))
      }}
      project={task.project_id}
      scope={accessScope}
      mode={task.runtime_mode}
      blocked={target === null || disabled || !client?.connected}
      disabled={locked || saving}
      choose={async (mode) => {
        if (locked || saving || !client?.connected) return false
        setSaving(true)
        try {
          if (target) return await changeAccess(target, mode)
          if (!onChange) return false
          await onChange({ runtime_mode: mode })
          return true
        } finally {
          setSaving(false)
        }
      }}
    />
  )
  const picker = (
    <>
      {choices.length > 0 && (
        <KeyboardChoicePicker
          key={JSON.stringify([
            task.project_id,
            task.id,
            task.provider,
            task.model,
            task.reasoning_effort,
            task.service_tier,
            providerLocked,
          ])}
          mode="favorites"
          rows={choices}
          blocked={saving}
          terminalFocused={terminalFocused}
          choose={(row) => {
            if (row.kind === 'favorite') pickFavorite.current?.(row.combo, !row.recent)
          }}
        />
      )}
      {efforts.length > 0 && target !== null && (
        <KeyboardChoicePicker
          key={JSON.stringify([
            task.id,
            task.provider,
            task.model,
            task.reasoning_effort,
            task.service_tier,
            locked,
          ])}
          mode="effort"
          rows={efforts}
          blocked={disabled || saving || !client?.connected}
          disabled={locked}
          terminalFocused={terminalFocused}
          choose={(row) => {
            if (row.kind === 'effort') void update({ reasoning_effort: row.value }, true)
          }}
        />
      )}
    </>
  )
  const controls = !client ? null : keyboardOnly ? (
    <>
      {picker}
      {error && <div role="alert">{error}</div>}
    </>
  ) : (
    <div className={styles.root}>
      {picker}
      <label>
        Model{' '}
        <select
          aria-label="Model"
          value={task.model ?? ''}
          disabled={disabled || saving || !models.length}
          onChange={(event) => {
            const next = models.find((item) => item.id === event.target.value)
            void update({
              model: event.target.value || null,
              reasoning_effort: next?.default_reasoning_effort ?? null,
              service_tier: next?.default_service_tier ?? null,
              context_window: next?.default_context_window ?? null,
            })
          }}
        >
          <option value="">Default</option>
          {task.model && !models.some((item) => item.id === task.model) && (
            <option value={task.model}>{task.model}</option>
          )}
          {models.map((item) => (
            <option key={item.id} value={item.id}>
              {item.name}
            </option>
          ))}
        </select>
      </label>
      {model && model.reasoning_efforts.length > 0 && (
        <label>
          Reasoning{' '}
          <select
            aria-label="Reasoning"
            value={task.reasoning_effort ?? ''}
            disabled={disabled || saving}
            onChange={(event) => {
              void update({ reasoning_effort: event.target.value || null })
            }}
          >
            <option value="">Default</option>
            {model.reasoning_efforts.map((item) => (
              <option key={item.id} value={item.id}>
                {item.label}
              </option>
            ))}
          </select>
        </label>
      )}
      {model && model.service_tiers.length > 0 && (
        <label>
          Service tier{' '}
          <select
            aria-label="Service tier"
            value={task.service_tier ?? ''}
            disabled={disabled || saving}
            onChange={(event) => {
              void update({ service_tier: event.target.value || null })
            }}
          >
            <option value="">Default</option>
            {model.service_tiers.map((item) => (
              <option key={item.id} value={item.id}>
                {item.label}
              </option>
            ))}
          </select>
        </label>
      )}
      {model && model.context_windows.length > 0 && (
        <label>
          Context{' '}
          <select
            aria-label="Context window"
            value={task.context_window ?? ''}
            disabled={disabled || saving}
            onChange={(event) => {
              void update({ context_window: event.target.value || null })
            }}
          >
            <option value="">Default</option>
            {model.context_windows.map((item) => (
              <option key={item.id} value={item.id}>
                {item.label}
              </option>
            ))}
          </select>
        </label>
      )}
      {error && (
        <span className={styles.error} role="status">
          {error}
        </span>
      )}
    </div>
  )
  return (
    <>
      {controls}
      <ComposerModelControls.Provider
        value={
          <>
            {preset}
            {access}
          </>
        }
      >
        {children}
      </ComposerModelControls.Provider>
    </>
  )
}

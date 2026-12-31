import { ProviderSwitchDialog } from './provider-switch-dialog'
import { proposeSwitch, switchProvider, type SwitchProposal } from './provider-switch'
import { providers } from './sidebar-model-detail'
import { autoCatalog } from './auto-route'
import { PickerFavoriteHost, type PickFavorite } from './picker-favorite'
import { ModelPickerControl } from './model-picker-control'
import { modelTraits } from './model-traits'
import { ModelTraitsMenu } from './model-traits-menu'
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
import { DesktopLanguage, desktopText } from './desktop-language'
import { KeyboardChoicePicker } from './workspace-keyboard-picker'
import { effortOptions } from './workspace-keyboard'
import { favoriteCycleOptions } from './favorite-cycle'
import { sessionProviderLocked, type ProviderKind } from '@waku/client'
import { favoriteCatalog, sidebarProviderModels } from './sidebar-model-detail'
import type { CompactTarget } from './compact-context'
import { chooseModelTrait, effortLocked, providerCatalog, type ModelTrait } from './model-settings'
import type { AgentSession, ProviderModel, ProviderAgentPreset, WakuClient } from '@waku/client'
import { createContext, useContext, useEffect, useLayoutEffect, useRef, useState } from 'react'
import {
  DesktopFavorites,
  favoriteKeys,
  dispatchFavorite,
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

export const ModelShortcutOwner = createContext<
  ((taskId: string, client: WakuClient | null) => boolean) | null
>(null)
export const ComposerModelControls = createContext<React.ReactNode>(null)

type Options = {
  client: WakuClient | null
  task: AgentSession
  disabled: boolean
  target?: CompactTarget | null
  accessScope: string | null
  panel?: boolean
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
  terminalFocused: terminalOwnsKeys,
  panel = false,
  onChange,
}: Options & { children: React.ReactNode }) {
  const locale = useContext(DesktopLanguage)
  const ownsKeys = useContext(ModelShortcutOwner)
  const terminalFocused = () => !!terminalOwnsKeys?.() || (!!ownsKeys && !ownsKeys(task.id, client))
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

  async function update(patch: Partial<Patch>, trait?: ModelTrait) {
    if (saving) return
    setSaving(true)
    setError(null)
    try {
      if (trait && target) await chooseModelTrait(target, trait, patch[trait] ?? null)
      else await onChange?.(patch)
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : 'Could not change model settings.')
    } finally {
      setSaving(false)
    }
  }
  const efforts = effortOptions(locale, task, models)
  const locked = effortLocked(task.status) || (liveStatus !== undefined && effortLocked(liveStatus))
  const traits = modelTraits(locale, task, models, efforts)
  function chooseTrait(field: ModelTrait, value: string | null) {
    if (
      disabled ||
      locked ||
      saving ||
      !client?.connected ||
      target === null ||
      task[field] === value
    )
      return
    void update({ [field]: value }, field)
  }
  const { slots, windows, recent, routing } = useContext(DesktopFavorites)
  const allowAuto = draft && routing !== undefined && routing !== 'disabled'
  const canSwitch =
    !!target?.providerSwitched &&
    !draft &&
    !task.boss_managed &&
    (task.detail_loaded !== false || !!transcriptReady)
  const providerLocked = !canSwitch && !!target && !target.draft && sessionProviderLocked(task)
  const [proposal, setProposal] = useState<SwitchProposal | null>(null)
  useEffect(() => {
    setProposal(null)
  }, [task.id, client, task.provider, locked, disabled])
  function respond(confirm: boolean) {
    setProposal(null)
    if (!confirm || !proposal || locked || disabled || saving || !proposal.owner.current()) return
    setSaving(true)
    proposal.owner.notify(
      desktopText(locale, 'provider_switch.working', {
        provider: providers[proposal.destination.provider].name,
      }),
    )
    void switchProvider(proposal)
      .then((session) => proposal.owner.providerSwitched?.(session))
      .catch((cause) => {
        if (proposal.owner.current())
          setError(desktopText(locale, 'provider_switch.failed', { error: String(cause) }))
      })
      .finally(() => setSaving(false))
  }
  const [catalogs, setCatalogs] = useState<{
    client: WakuClient
    hints: Map<number, string>
    values: Map<ProviderKind, Awaited<ReturnType<typeof favoriteCatalog>>>
  }>()
  const pickerEnabled = !disabled && !locked && target !== null && client?.connected
  const cycleEnabled = pickerEnabled && !!(slots.length || recent.length)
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
  const pickFavorite = useRef<PickFavorite | null>(null)
  const latest = useRef({ target, onChange, terminalFocused, saving })
  useLayoutEffect(() => {
    latest.current = { target, onChange, terminalFocused, saving }
  })
  useLayoutEffect(() => {
    if (!pickerEnabled || !client) return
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
      dispatchFavorite(
        profile,
        event,
        slots,
        (favorite) => pickFavorite.current?.(favorite, true),
        {
          blocked: () =>
            !!document.querySelector(
              '[role="dialog"], [role="alertdialog"], [role="menu"], [role="listbox"]',
            ),
        },
      )
    }
    pickFavorite.current = (favorite, fillDefault) => {
      const owner = latest.current.target
      // Terminal focus excludes global shortcuts. A choice made inside the
      // picker remains valid while WebKit's focus-out notification is in flight.
      if (pending || latest.current.saving || !client.connected || owner === null) return
      const current = () => mounted && (owner === undefined || !!owner?.current())
      pending = true
      setSaving(true)
      setError(null)
      const selection =
        favorite === 'auto'
          ? (async () => {
              if (!allowAuto || task.auto_route) return
              const catalog = await autoCatalog(client, task, current)
              if (!catalog.size) throw new Error('No installed providers can run this task.')
              return {
                latest: task,
                patch: { auto_route: true, route_decision: null },
                switching: false,
                missing: false,
              }
            })()
          : resolveFavorite(
              client,
              task,
              owner?.draft ?? true,
              favorite,
              windows,
              current,
              fillDefault,
              canSwitch,
            )
      void selection
        .then(async (result) => {
          if (!result || !current() || !client?.connected) return
          const { latest: session, patch } = result
          if (result.switching) {
            if (owner?.providerSwitched)
              setProposal(proposeSwitch(owner, session, { ...session, ...patch }, result.missing))
            return
          }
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
    allowAuto,
    canSwitch,
    pickerEnabled,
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
      blocked={panel || target === null || disabled || !client?.connected}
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
            if (row.kind === 'effort') chooseTrait('reasoning_effort', row.value)
          }}
        />
      )}
    </>
  )
  return (
    <PickerFavoriteHost.Provider value={pickFavorite}>
      {proposal && <ProviderSwitchDialog proposal={proposal} respond={respond} />}
      {client && picker}
      {error && (
        <div className={styles.root}>
          <span className={styles.error} role="alert">
            {error}
          </span>
        </div>
      )}
      <ComposerModelControls.Provider
        value={
          <>
            <ModelPickerControl
              key={JSON.stringify([
                task.id,
                task.provider,
                task.model,
                accessScope,
                providerLocked,
              ])}
              client={client}
              task={task}
              models={models}
              allowAuto={allowAuto}
              locked={providerLocked}
              terminalFocused={terminalFocused}
              chipDisabled={panel && !draft}
              disabled={!pickerEnabled || saving}
              choose={(combo) => pickFavorite.current?.(combo, false)}
            />
            {traits && (
              <ModelTraitsMenu
                key={JSON.stringify([task.id, task.provider, task.model])}
                traits={traits}
                disabled={
                  (panel && !draft) ||
                  target === null ||
                  disabled ||
                  locked ||
                  saving ||
                  !client?.connected
                }
                choose={chooseTrait}
              />
            )}
            {preset}
            {access}
          </>
        }
      >
        {children}
      </ComposerModelControls.Provider>
    </PickerFavoriteHost.Provider>
  )
}

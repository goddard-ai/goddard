import { DesktopLanguage } from './desktop-language'
import { KeyboardChoicePicker } from './workspace-keyboard-picker'
import { effortOptions } from './workspace-keyboard'
import { sidebarProviderModels } from './sidebar-model-detail'
import type { CompactTarget } from './compact-context'
import { chooseEffort, effortLocked, providerModels, selectedModel } from './model-settings'
import type { AgentSession, ProviderModel, WakuClient } from '@waku/client'
import { useContext, useEffect, useState } from 'react'
import styles from './model-options.style'

type Patch = Pick<AgentSession, 'model' | 'reasoning_effort' | 'service_tier' | 'context_window'>

export function ModelOptions({
  client,
  task,
  disabled,
  target,
  liveStatus,
  terminalFocused,
  onChange,
}: {
  client: WakuClient
  task: AgentSession
  disabled: boolean
  target?: CompactTarget | null
  liveStatus?: AgentSession['status']
  terminalFocused?: () => boolean
  onChange?: (patch: Partial<Patch>) => Promise<void>
}) {
  const locale = useContext(DesktopLanguage)
  const [catalog, setCatalog] = useState<{
    client: WakuClient
    provider: AgentSession['provider']
    models: ProviderModel[]
  }>()
  const models =
    catalog?.client === client && catalog.provider === task.provider ? catalog.models : []
  const keyboardOnly = !onChange
  const [error, setError] = useState<string | null>(null)
  const [saving, setSaving] = useState(false)
  useEffect(() => {
    let active = true
    setCatalog(undefined)
    setError(null)
    const lookup = keyboardOnly
      ? sidebarProviderModels(client, task.provider, () => active)
      : providerModels(client, task.provider)
    void lookup
      .then((models) => {
        if (active) setCatalog({ client, provider: task.provider, models })
      })
      .catch((cause) => {
        if (active && !keyboardOnly)
          setError(cause instanceof Error ? cause.message : 'Could not load models.')
      })
    return () => {
      active = false
    }
  }, [client, task.provider, keyboardOnly])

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
  const picker = efforts.length > 0 && target !== null && (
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
      blocked={disabled || saving || !client.connected}
      disabled={locked}
      terminalFocused={terminalFocused}
      choose={(row) => {
        if (row.kind === 'effort') void update({ reasoning_effort: row.value }, true)
      }}
    />
  )
  if (keyboardOnly)
    return (
      <>
        {picker}
        {error && <div role="alert">{error}</div>}
      </>
    )
  return (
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
}

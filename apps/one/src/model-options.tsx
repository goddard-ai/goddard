import type { AgentSession, ProviderModel, WakuClient } from '@waku/client'
import { useEffect, useState } from 'react'
import styles from './model-options.style'

type Patch = Pick<AgentSession, 'model' | 'reasoning_effort' | 'service_tier' | 'context_window'>

export function ModelOptions({
  client,
  task,
  disabled,
  onChange,
}: {
  client: WakuClient
  task: AgentSession
  disabled: boolean
  onChange: (patch: Partial<Patch>) => Promise<void>
}) {
  const [models, setModels] = useState<ProviderModel[]>([])
  const [error, setError] = useState<string | null>(null)
  const [saving, setSaving] = useState(false)
  useEffect(() => {
    let active = true
    setModels([])
    setError(null)
    void (async () => {
      const settings = await client.request({ type: 'getSettings' })
      if (settings.type !== 'settings') throw new Error('Could not load provider settings.')
      const response = await client.request({
        type: 'probeProvider',
        provider: task.provider,
        binaryOverride: settings.settings.provider_binary_overrides?.[task.provider] ?? null,
        discoverModels: true,
        probeVersion: false,
      })
      if (response.type !== 'providerProbe') throw new Error('Could not load models.')
      if (active) setModels(response.probe.models)
    })().catch((cause) => {
      if (active) setError(cause instanceof Error ? cause.message : 'Could not load models.')
    })
    return () => {
      active = false
    }
  }, [client, task.provider])

  const model =
    models.find((item) => item.id === task.model) ??
    (!task.model ? (models.find((item) => item.is_default) ?? models[0]) : undefined)
  async function update(patch: Partial<Patch>) {
    if (saving) return
    setSaving(true)
    setError(null)
    try {
      await onChange(patch)
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : 'Could not change model settings.')
    } finally {
      setSaving(false)
    }
  }
  return (
    <div className={styles.root}>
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

import type { WakuClient } from '@waku/client'
import { useEffect, useState } from 'react'

export function WorktreeBasePicker({
  client,
  projectPath,
  value,
  disabled,
  onChange,
}: {
  client: WakuClient
  projectPath: string
  value: string | null
  disabled: boolean
  onChange: (value: string | null) => void
}) {
  const [branches, setBranches] = useState<string[]>([])
  const [loading, setLoading] = useState(true)
  const [error, setError] = useState<string | null>(null)
  useEffect(() => {
    let active = true
    setLoading(true)
    setError(null)
    setBranches([])
    void client
      .request({ type: 'workspace', operation: { type: 'inspectBranches', cwd: projectPath } })
      .then((response) => {
        if (!active) return
        if (
          response.type !== 'workspace' ||
          response.result.type !== 'branches' ||
          !response.result.snapshot
        )
          throw new Error('Could not load project branches.')
        setBranches(response.result.snapshot.branches.map((branch) => branch.name))
        setLoading(false)
      })
      .catch((cause) => {
        if (active) {
          setError(cause instanceof Error ? cause.message : 'Could not load project branches.')
          setLoading(false)
        }
      })
    return () => {
      active = false
    }
  }, [client, projectPath])
  return (
    <label>
      Base branch{' '}
      <select
        aria-label="Base branch"
        value={value ?? ''}
        disabled={disabled || loading || !!error}
        onChange={(event) => onChange(event.target.value || null)}
      >
        <option value="">Default branch</option>
        {value && !branches.includes(value) && <option value={value}>{value}</option>}
        {branches.map((branch) => (
          <option key={branch} value={branch}>
            {branch}
          </option>
        ))}
      </select>
      {loading && <span role="status">Loading branches…</span>}
      {error && <span role="alert">{error}</span>}
    </label>
  )
}

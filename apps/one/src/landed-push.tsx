import type { WakuClient } from '@waku/client'
import { useEffect, useRef, useState } from 'react'

export function LandedPush({
  client,
  cwd,
  base,
}: {
  client: WakuClient
  cwd: string
  base: string
}) {
  const [upstream, setUpstream] = useState<{ name: string; ahead: number | null } | null>(null)
  const [pushing, setPushing] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [revision, setRevision] = useState(0)
  const busy = useRef(false)
  useEffect(() => {
    let active = true
    setUpstream(null)
    void client
      .request({ type: 'workspace', operation: { type: 'basePushState', cwd, base } })
      .then((response) => {
        if (!active) return
        if (response.type !== 'workspace' || response.result.type !== 'basePushState')
          throw new Error('Could not load base branch status.')
        const state = response.result.state
        setUpstream(state.upstream ? { name: state.upstream, ahead: state.ahead } : null)
      })
      .catch((cause) => {
        if (active)
          setError(cause instanceof Error ? cause.message : 'Could not load base branch status.')
      })
    return () => {
      active = false
    }
  }, [client, cwd, base, revision])
  async function push() {
    if (busy.current || !upstream || upstream.ahead === 0) return
    busy.current = true
    setPushing(true)
    setError(null)
    try {
      const response = await client.request({
        type: 'workspace',
        operation: { type: 'pushBase', cwd, base },
      })
      if (response.type !== 'workspace' || response.result.type !== 'pushBase')
        throw new Error('Could not confirm the push.')
      const outcome = response.result.outcome
      if ('rejected' in outcome) throw new Error(outcome.rejected.message)
      if ('noUpstream' in outcome) throw new Error('The base branch has no upstream.')
    } catch (cause) {
      setError(
        `${cause instanceof Error ? cause.message : 'Could not confirm the push.'} Check the remote before retrying.`,
      )
    } finally {
      busy.current = false
      setPushing(false)
      setRevision((value) => value + 1)
    }
  }
  return (
    <div>
      {upstream &&
        (upstream.ahead === 0 ? (
          <span>Up to date with {upstream.name}</span>
        ) : (
          <button type="button" disabled={pushing} onClick={() => void push()}>
            {pushing ? 'Pushing…' : `Push ${base} to ${upstream.name}`}
          </button>
        ))}
      {error && <p role="alert">{error}</p>}
    </div>
  )
}

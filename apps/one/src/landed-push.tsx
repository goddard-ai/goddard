import { ShowPushFailure } from './base-push-dialog'
import { BasePushFailure, pushLandedBase } from './landed-push-action'
import type { WakuClient } from '@waku/client'
import { useContext, useEffect, useRef, useState } from 'react'

export function LandedPush({
  client,
  cwd,
  base,
  current,
  checkout,
}: {
  client: WakuClient
  cwd: string
  base: string
  current?: () => boolean
  checkout?: string
}) {
  const showFailure = useContext(ShowPushFailure)
  const [upstream, setUpstream] = useState<{ name: string; ahead: number | null } | null>(null)
  const [pushing, setPushing] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [revision, setRevision] = useState(0)
  const busy = useRef(false)
  const mounted = useRef(false)
  const scope = useRef({ client, cwd, base })
  scope.current = { client, cwd, base }
  useEffect(() => {
    mounted.current = true
    return () => {
      mounted.current = false
    }
  }, [])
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
      await pushLandedBase(
        client,
        cwd,
        base,
        upstream.name,
        () =>
          mounted.current &&
          scope.current.client === client &&
          scope.current.cwd === cwd &&
          scope.current.base === base &&
          (current?.() ?? true),
        checkout,
      )
    } catch (cause) {
      if (
        cause instanceof BasePushFailure &&
        mounted.current &&
        scope.current.client === client &&
        scope.current.cwd === cwd &&
        scope.current.base === base &&
        (current?.() ?? true) &&
        showFailure?.(cause, () => {
          if (mounted.current) setRevision((value) => value + 1)
        })
      )
        return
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

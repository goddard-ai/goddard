import { landingStore, type WakuClient } from '@waku/client'
import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from 'react'

type Props = {
  client: WakuClient
  taskId: string
  historyGeneration: number
  cwd: string
  daemon: string
  base: string | null
  target: string | null
  disabled: boolean
  onChanged: () => void
  onBusyChange: (busy: boolean) => void
  onResolveConflict: (prompt: string) => Promise<void>
}

export function GitLanding(props: Props) {
  const legacyKey = `goddard.one.legacy-landing:${JSON.stringify([props.daemon, props.cwd])}`
  const [legacyPending, setLegacyPending] = useState(() => {
    try {
      return localStorage.getItem(legacyKey) !== null
    } catch {
      return true
    }
  })
  if (!props.client.landingQueueAvailable || legacyPending)
    return (
      <LegacyLanding
        {...props}
        onChanged={() => {
          try {
            setLegacyPending(localStorage.getItem(legacyKey) !== null)
          } catch {
            setLegacyPending(true)
          }
          props.onChanged()
        }}
      />
    )
  return <QueuedLanding {...props} />
}

function QueuedLanding({
  client,
  taskId,
  historyGeneration,
  cwd,
  daemon,
  base,
  target,
  disabled,
  onChanged,
  onBusyChange,
  onResolveConflict,
}: Props) {
  const store = landingStore(client)
  const subscribe = useCallback(
    (listener: () => void) => store.subscribe(taskId, cwd, listener),
    [store, taskId, cwd],
  )
  const getSnapshot = useCallback(() => store.get(taskId, cwd), [store, taskId, cwd])
  const view = useSyncExternalStore(subscribe, getSnapshot, getSnapshot)
  const [confirming, setConfirming] = useState(false)
  const [acknowledged, setAcknowledged] = useState<string | null>(null)
  const [actionError, setActionError] = useState<string | null>(null)
  const [aborting, setAborting] = useState(false)
  const abortInFlight = useRef(false)
  const jobId = view.job?.id ?? null
  const acknowledgementKey = jobId
    ? `goddard.one.landing-ack:${JSON.stringify([daemon, cwd, jobId])}`
    : null
  useEffect(() => {
    setAcknowledged(null)
    if (!acknowledgementKey || !jobId) return
    try {
      if (localStorage.getItem(acknowledgementKey) === 'resolved') setAcknowledged(jobId)
    } catch {
      // Keep the conflict visible when its acknowledgement cannot be read.
    }
  }, [acknowledgementKey, jobId])

  function acknowledgeConflict() {
    if (!acknowledgementKey || !jobId) return
    try {
      localStorage.setItem(acknowledgementKey, 'resolved')
      setAcknowledged(jobId)
      onChanged()
    } catch {
      setActionError('Could not save the landing resolution state.')
    }
  }
  const busy =
    view.phase === 'submitting' ||
    view.phase === 'canceling' ||
    view.job?.state === 'queued' ||
    view.job?.state === 'running'
  const outcome = view.job?.result?.type === 'land' ? view.job.result.outcome : null
  async function saveReceipt(
    landed: Extract<NonNullable<typeof outcome>, { landed: unknown }>['landed'],
  ) {
    if (!client.landingReceiptsAvailable) return
    const id = store.get(taskId, cwd).job?.id
    if (!id) throw new Error('The landing completed, but its receipt identity is unavailable.')
    const receipt = {
      id,
      turn_id: null,
      role: 'system' as const,
      content: `Landed on ${landed.base}`,
      notice: {
        type: 'landed' as const,
        base: landed.base,
        commits: landed.commits,
        ahead: landed.ahead,
      },
      created_at: Math.floor(Date.now() / 1000),
      streaming: false,
    }
    const response = await client.request(
      { type: 'saveLandingReceipt', historyGeneration, receipt, settled: false },
      taskId,
    )
    if (response.type !== 'ack')
      throw new Error('The daemon did not acknowledge the landing notice.')
  }
  const conflict = !!outcome && 'conflict' in outcome && acknowledged !== view.job?.id
  useEffect(() => {
    onBusyChange(!!busy || aborting || view.phase === 'unavailable' || conflict)
    return () => onBusyChange(false)
  }, [busy, aborting, view.phase, conflict, onBusyChange])

  async function abortLanding() {
    if (abortInFlight.current || !conflict) return
    abortInFlight.current = true
    setAborting(true)
    setActionError(null)
    try {
      const response = await client.request(
        { type: 'workspace', operation: { type: 'abortSync', cwd } },
        taskId,
      )
      if (response.type !== 'workspace' || response.result.type !== 'ack')
        throw new Error('Could not confirm that the landing was aborted.')
      acknowledgeConflict()
    } catch (cause) {
      setActionError(
        `${cause instanceof Error ? cause.message : 'Could not abort the landing.'} Check the checkout before retrying.`,
      )
    } finally {
      abortInFlight.current = false
      setAborting(false)
    }
  }
  return (
    <section>
      {target && (
        <button
          type="button"
          disabled={
            disabled ||
            !!busy ||
            conflict ||
            view.phase === 'unavailable' ||
            !client.landingQueueAvailable
          }
          onClick={() => setConfirming(true)}
        >
          Land onto {target}
        </button>
      )}
      {confirming && (
        <div
          role="dialog"
          aria-label="Land changes"
          onKeyDown={(event) => {
            if (event.key === 'Escape') setConfirming(false)
          }}
        >
          <p>Land this worktree’s commits onto {target}?</p>
          <button
            type="button"
            disabled={disabled || !!busy}
            onClick={() => {
              setConfirming(false)
              void store
                .land(taskId, cwd, base)
                .then(async (result) => {
                  if ('landed' in result) await saveReceipt(result.landed)
                })
                .catch((cause) =>
                  setActionError(
                    cause instanceof Error ? cause.message : 'Could not save landing notice.',
                  ),
                )
                .finally(onChanged)
            }}
          >
            Land changes
          </button>
          <button type="button" onClick={() => setConfirming(false)}>
            Cancel
          </button>
        </div>
      )}
      {view.phase === 'unavailable' && (
        <p role="alert">
          {view.error}{' '}
          <button type="button" onClick={() => store.retryStatus(taskId, cwd)}>
            Check status
          </button>
        </p>
      )}
      {view.phase === 'submitting' && <p role="status">Starting landing…</p>}
      {view.job?.state === 'queued' && (
        <p role="status">
          Queued for landing {view.job.position ? `(${view.job.position})` : ''}{' '}
          <button
            type="button"
            disabled={view.phase === 'canceling'}
            onClick={() => void store.cancel(taskId, cwd)}
          >
            Cancel landing
          </button>
        </p>
      )}
      {view.job?.state === 'running' && <p role="status">Landing changes…</p>}
      {view.job?.state === 'canceled' && <p role="status">Landing canceled.</p>}
      {view.job?.result?.type === 'failed' && <p role="alert">{view.job.result.message}</p>}
      {outcome && 'landed' in outcome && <p role="status">Landed onto {outcome.landed.base}.</p>}
      {outcome && 'alreadyLanded' in outcome && (
        <p role="status">Already landed onto {outcome.alreadyLanded.base}.</p>
      )}
      {conflict && outcome && 'conflict' in outcome && (
        <div role="alert">
          <p>
            Landing onto {outcome.conflict.base} stopped on conflicts. Resolve the{' '}
            {outcome.conflict.in_progress} before landing again. {outcome.conflict.files.join(', ')}
          </p>
          <button
            type="button"
            disabled={aborting}
            onClick={() => {
              const description = `Landing onto ${outcome.conflict.base} stopped on conflicts. Resolve the conflicts, complete the ${outcome.conflict.in_progress}, and finish landing the worktree onto ${outcome.conflict.base}.`
              void onResolveConflict(description).catch((cause) =>
                setActionError(
                  cause instanceof Error ? cause.message : 'Could not prepare resolution prompt.',
                ),
              )
            }}
          >
            Resolve in chat
          </button>
          <button type="button" disabled={aborting} onClick={() => void abortLanding()}>
            {aborting ? 'Aborting…' : 'Abort landing'}
          </button>
          <button type="button" disabled={aborting} onClick={acknowledgeConflict}>
            I resolved the landing
          </button>
        </div>
      )}
      {actionError && <p role="alert">{actionError}</p>}
    </section>
  )
}

function LegacyLanding({
  client,
  taskId,
  cwd,
  daemon,
  base,
  target,
  disabled,
  onChanged,
  onBusyChange,
  onResolveConflict,
}: Props) {
  const key = `goddard.one.legacy-landing:${JSON.stringify([daemon, cwd])}`
  const [state, setState] = useState<string | null>(() => {
    try {
      return localStorage.getItem(key)
    } catch {
      return 'unknown'
    }
  })
  const [confirming, setConfirming] = useState(false)
  const [pending, setPending] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [notice, setNotice] = useState<string | null>(null)
  const busy = useRef(false)
  useEffect(() => {
    onBusyChange(pending || !!state)
    return () => onBusyChange(false)
  }, [pending, state, onBusyChange])
  function clearState() {
    try {
      localStorage.removeItem(key)
      setState(null)
      onChanged()
    } catch {
      setError('Could not update landing state.')
    }
  }
  async function land() {
    if (busy.current || state || disabled) return
    try {
      localStorage.setItem(key, 'pending')
      setState('pending')
      onChanged()
    } catch {
      setError('Could not save landing state.')
      return
    }
    busy.current = true
    setPending(true)
    setError(null)
    try {
      const response = await client.request(
        { type: 'workspace', operation: { type: 'land', cwd, base, strategy: 'rebase' } },
        taskId,
      )
      if (response.type !== 'workspace' || response.result.type !== 'land')
        throw new Error('Could not confirm the landing.')
      const outcome = response.result.outcome
      if ('conflict' in outcome) {
        const description = `Landing onto ${outcome.conflict.base} stopped on conflicts. Resolve the ${outcome.conflict.in_progress} and finish landing. ${outcome.conflict.files.join(', ')}`
        localStorage.setItem(key, description)
        setState(description)
      } else {
        clearState()
        setNotice('Landing completed.')
      }
    } catch (cause) {
      setError(
        `${cause instanceof Error ? cause.message : 'Could not confirm the landing.'} Check the checkout before retrying.`,
      )
    } finally {
      busy.current = false
      setPending(false)
      onChanged()
    }
  }
  async function abort() {
    if (busy.current || !state) return
    busy.current = true
    setPending(true)
    try {
      const response = await client.request(
        { type: 'workspace', operation: { type: 'abortSync', cwd } },
        taskId,
      )
      if (response.type !== 'workspace' || response.result.type !== 'ack')
        throw new Error('Could not confirm that landing was aborted.')
      clearState()
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : 'Could not abort landing.')
    } finally {
      busy.current = false
      setPending(false)
      onChanged()
    }
  }
  return (
    <section>
      {target && (
        <button
          type="button"
          disabled={disabled || pending || !!state}
          onClick={() => setConfirming(true)}
        >
          Land onto {target}
        </button>
      )}
      {confirming && (
        <div role="dialog" aria-label="Land changes">
          <p>Land this worktree’s commits onto {target}?</p>
          <button
            type="button"
            disabled={disabled || pending || !!state}
            onClick={() => {
              setConfirming(false)
              void land()
            }}
          >
            Land changes
          </button>
          <button type="button" onClick={() => setConfirming(false)}>
            Cancel
          </button>
        </div>
      )}
      {pending && <p role="status">Landing operation in progress…</p>}
      {state && !pending && (
        <div role="alert">
          <p>
            {state === 'pending' || state === 'unknown'
              ? 'The landing outcome is unknown. Check the checkout before continuing.'
              : state}
          </p>
          {state.startsWith('Landing onto ') && (
            <button
              type="button"
              onClick={() =>
                void onResolveConflict(state).catch((cause) =>
                  setError(
                    cause instanceof Error ? cause.message : 'Could not prepare resolution prompt.',
                  ),
                )
              }
            >
              Resolve in chat
            </button>
          )}
          <button type="button" onClick={() => void abort()}>
            Abort landing
          </button>
          <button type="button" onClick={clearState}>
            I checked the checkout
          </button>
        </div>
      )}
      {error && <p role="alert">{error}</p>}
      {notice && <p role="status">{notice}</p>}
    </section>
  )
}

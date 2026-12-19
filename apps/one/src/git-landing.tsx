import { landingReceipts } from './landing-receipt'
import {
  checkLandingQueue,
  legacyConflict,
  mergeLandingInstead,
  ownsLandingConflict,
} from './git-landing-recovery'
import { landingStore, type WakuClient } from '@waku/client'
import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from 'react'

type Props = {
  client: WakuClient
  taskId: string
  historyGeneration: number
  incognito: boolean
  cwd: string
  daemon: string
  base: string | null
  target: string | null
  current: () => boolean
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
  incognito,
  cwd,
  daemon,
  base,
  target,
  disabled,
  current,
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
  function receipts() {
    let storage: Storage | null = null
    try {
      storage = localStorage
    } catch {}
    return landingReceipts({ daemon, taskId, cwd, historyGeneration, incognito }, storage)
  }
  useEffect(() => {
    if (incognito || view.phase !== 'known' || !client.landingReceiptsAvailable) return
    let active = true
    void receipts()
      .recover(client, () => active && current())
      .then((changed) => {
        if (active && changed) onChanged()
      })
      .catch(() => {
        if (active)
          setActionError('Could not recover the landing notice. Reopen Git to check again.')
      })
    return () => {
      active = false
    }
  }, [
    client,
    daemon,
    taskId,
    cwd,
    historyGeneration,
    incognito,
    view.phase,
    jobId,
    view.job?.state,
  ])
  function submitLanding(resolved: string | null, strategy: 'rebase' | 'merge') {
    if (!client.landingReceiptsAvailable) return store.land(taskId, cwd, resolved, strategy)
    const journal = receipts()
    return store.land(
      taskId,
      cwd,
      resolved,
      strategy,
      (id, landed) => {
        void journal
          .save(client, id, landed)
          .then(onChanged)
          .catch((cause) =>
            setActionError(
              cause instanceof Error ? cause.message : 'Could not save landing notice.',
            ),
          )
      },
      (id) => {
        try {
          journal.remember(id)
        } catch {
          setActionError(
            'Could not save landing recovery state. Keep the app open until landing finishes.',
          )
        }
      },
    )
  }
  const conflict = !!outcome && 'conflict' in outcome && acknowledged !== view.job?.id
  useEffect(() => {
    onBusyChange(!!busy || aborting || view.phase === 'unavailable' || conflict)
    return () => onBusyChange(false)
  }, [busy, aborting, view.phase, conflict, onBusyChange])

  const owned = view.phase === 'known' && ownsLandingConflict(view.job, taskId, cwd)
  async function abortLanding(merge = false) {
    if (
      abortInFlight.current ||
      !conflict ||
      !owned ||
      !current() ||
      !outcome ||
      !('conflict' in outcome)
    )
      return
    const stillCurrent = () => {
      const latest = store.get(taskId, cwd)
      return (
        current() &&
        latest.phase === 'known' &&
        latest.job?.id === jobId &&
        ownsLandingConflict(latest.job, taskId, cwd)
      )
    }
    if (!view.job || !stillCurrent()) return
    abortInFlight.current = true
    setAborting(true)
    setActionError(null)
    try {
      await checkLandingQueue(client, view.job)
      if (!stillCurrent()) return
      if (merge) {
        await mergeLandingInstead(
          client,
          taskId,
          cwd,
          outcome.conflict,
          stillCurrent,
          acknowledgeConflict,
          (resolved) => submitLanding(resolved, 'merge'),
        )
        return
      }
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
      onChanged()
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
            aborting ||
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
            disabled={disabled || !!busy || aborting || conflict}
            onClick={() => {
              setConfirming(false)
              if (!current()) return
              void submitLanding(base, 'rebase')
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
          {owned && outcome.conflict.in_progress === 'rebase' && (
            <button
              type="button"
              disabled={aborting || disabled}
              onClick={() => void abortLanding(true)}
            >
              Merge instead
            </button>
          )}
          <button type="button" disabled={aborting || !owned} onClick={() => void abortLanding()}>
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
  current,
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
  function clearState(expected = state) {
    try {
      if (localStorage.getItem(key) !== expected) throw new Error()
      localStorage.removeItem(key)
      setState(null)
      onChanged()
    } catch {
      setError('Could not update landing state.')
    }
  }
  const stopped = legacyConflict(state, taskId)
  const description = stopped
    ? `Landing onto ${stopped.base} stopped on conflicts. Resolve the ${stopped.in_progress} and finish landing. ${stopped.files.join(', ')}`
    : state?.startsWith('Landing onto ')
      ? state
      : null
  async function land(merge = false) {
    if (busy.current || disabled || !current() || (merge ? !stopped : !!state)) return
    const marker = 'pending:' + crypto.randomUUID()
    try {
      if (localStorage.getItem(key) !== state) throw new Error()
      if (!merge) {
        localStorage.setItem(key, marker)
        setState(marker)
        onChanged()
      }
    } catch {
      setError('Could not save landing state.')
      return
    }
    busy.current = true
    setPending(true)
    setError(null)
    try {
      const submit = async (resolved: string | null) => {
        const response = await client.request(
          {
            type: 'workspace',
            operation: { type: 'land', cwd, base: resolved, strategy: merge ? 'merge' : 'rebase' },
          },
          taskId,
        )
        if (response.type !== 'workspace' || response.result.type !== 'land')
          throw new Error('Could not confirm the landing.')
        return response.result.outcome
      }
      let expected = state
      const outcome =
        merge && stopped
          ? await mergeLandingInstead(
              client,
              taskId,
              cwd,
              stopped,
              () => current() && localStorage.getItem(key) === expected,
              () => {
                expected = marker
                localStorage.setItem(key, expected)
                setState(expected)
              },
              submit,
            )
          : await submit(base)
      if (localStorage.getItem(key) !== marker) throw new Error('The pending landing changed.')
      if ('conflict' in outcome) {
        const record = JSON.stringify({ taskId, marker, conflict: outcome.conflict })
        localStorage.setItem(key, record)
        setState(record)
      } else {
        clearState(marker)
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
    if (busy.current || !state || !current()) return
    busy.current = true
    setPending(true)
    try {
      if (localStorage.getItem(key) !== state || (state.startsWith('{') && !stopped))
        throw new Error('The pending landing changed.')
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
            {state.startsWith('pending') || state === 'unknown'
              ? 'The landing outcome is unknown. Check the checkout before continuing.'
              : (description ?? 'Check the checkout before continuing.')}
          </p>
          {description && (
            <button
              type="button"
              onClick={() =>
                void onResolveConflict(description).catch((cause) =>
                  setError(
                    cause instanceof Error ? cause.message : 'Could not prepare resolution prompt.',
                  ),
                )
              }
            >
              Resolve in chat
            </button>
          )}
          {stopped?.in_progress === 'rebase' && (
            <button type="button" disabled={disabled} onClick={() => void land(true)}>
              Merge instead
            </button>
          )}
          <button type="button" onClick={() => void abort()}>
            Abort landing
          </button>
          <button type="button" onClick={() => clearState()}>
            I checked the checkout
          </button>
        </div>
      )}
      {error && <p role="alert">{error}</p>}
      {notice && <p role="status">{notice}</p>}
    </section>
  )
}

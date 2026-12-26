import type { AgentSession, WakuClient } from '@waku/client'
import { AlertDialog } from 'one/ui'
import { useEffect, useRef, useState } from 'react'
import { inspectReclaimSpace, reclaimSpace, type ReclaimRow } from './reclaim-space'
import styles from './archive-dialog.style'

function sizeLabel(bytes: number) {
  if (bytes < 1024) return `${bytes} B`
  if (bytes < 1024 ** 2) return `${(bytes / 1024).toFixed(1)} KB`
  if (bytes < 1024 ** 3) return `${(bytes / 1024 ** 2).toFixed(1)} MB`
  return `${(bytes / 1024 ** 3).toFixed(1)} GB`
}

export function ReclaimSpaceDialog({ client, tasks, selected, current, close }: {
  client: WakuClient
  tasks: readonly AgentSession[]
  selected: () => string | null
  current: () => boolean
  close(): void
}) {
  const [rows, setRows] = useState<ReclaimRow[] | null>(null)
  const [unchecked, setUnchecked] = useState<Set<string>>(new Set())
  const [error, setError] = useState<string | null>(null)
  const [result, setResult] = useState<Awaited<ReturnType<typeof reclaimSpace>> | null>(null)
  const [working, setWorking] = useState(false)
  const workingRef = useRef(false)
  const active = useRef(false)
  const latest = useRef({ tasks, selected, current })
  latest.current = { tasks, selected, current }
  useEffect(() => {
    active.current = true
    const running = () => active.current && latest.current.current() && client.connected
    void inspectReclaimSpace(client, latest.current.tasks, latest.current.selected(), running)
      .then((items) => { if (running()) setRows(items) })
      .catch((cause) => {
        if (active.current) setError(cause instanceof Error ? cause.message : 'Could not inspect reclaimable space.')
      })
    return () => { active.current = false }
  }, [client])
  const chosen = rows?.filter((row) => !unchecked.has(row.taskId)) ?? []
  const total = chosen.reduce((sum, row) =>
    sum + (row.scratch?.bytes ?? 0) + row.paths.reduce((bytes, path) => bytes + path.bytes, 0), 0)

  async function confirm() {
    if (!chosen.length || workingRef.current) return
    workingRef.current = true
    setWorking(true)
    const outcome = await reclaimSpace(client, chosen, () => latest.current.selected(),
      () => active.current && latest.current.current() && client.connected)
    if (active.current) {
      setResult(outcome)
      setWorking(false)
    }
    workingRef.current = false
  }

  return <AlertDialog.Root open onOpenChange={(open) => { if (!open && !working) close() }}>
    <AlertDialog.Viewport>
      <AlertDialog.Backdrop />
      <AlertDialog.Popup className={styles.dialog}>
        <div className={styles.header}>
          <AlertDialog.Title className={styles.title}>Reclaim space</AlertDialog.Title>
          <AlertDialog.Description className={styles.description}>
            Remove build artifacts, dependencies, and scratch files from idle tasks.
          </AlertDialog.Description>
        </div>
        <div className={styles.summary}>
          {error ? <p role="alert">{error}</p> : result ? <>
            <p role="status">Reclaimed {sizeLabel(result.bytes)}.</p>
            {result.failures.map((failure, index) => <p role="alert" key={index}>{failure}</p>)}
          </> : rows === null ? <p role="status">Scanning idle tasks…</p> : !rows.length
            ? <p>No reclaimable files found.</p>
            : rows.map((row) => <label key={row.taskId} className={styles.row}>
              <input type="checkbox" checked={!unchecked.has(row.taskId)} disabled={working}
                onChange={() => setUnchecked((current) => {
                  const next = new Set(current)
                  if (next.has(row.taskId)) next.delete(row.taskId)
                  else next.add(row.taskId)
                  return next
                })} />{' '}
              {row.title || 'Task'} · {sizeLabel((row.scratch?.bytes ?? 0) + row.paths.reduce((sum, path) => sum + path.bytes, 0))}
              <div>{[...row.paths.map((path) => path.path), row.scratch?.path].filter(Boolean).join(', ')}</div>
            </label>)}
        </div>
        <div className={styles.buttons}>
          {!result && <button type="button" className={styles.row} disabled={!total || working}
            onClick={() => void confirm()}>{working ? 'Reclaiming…' : `Reclaim ${sizeLabel(total)}`}</button>}
          <AlertDialog.Close disabled={working} className={styles.row}>{result ? 'Done' : 'Cancel'}</AlertDialog.Close>
        </div>
      </AlertDialog.Popup>
    </AlertDialog.Viewport>
  </AlertDialog.Root>
}

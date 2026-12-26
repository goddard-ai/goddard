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

export type ReclaimSource = {
  id: string
  name?: string
  client: WakuClient
  tasks: readonly AgentSession[]
  selected: () => string | null
  current: () => boolean
}

type ScannedRow = ReclaimRow & { source: ReclaimSource; key: string }

export function ReclaimSpaceDialog({ sources, close }: {
  sources: readonly ReclaimSource[]
  close(): void
}) {
  const [rows, setRows] = useState<ScannedRow[] | null>(null)
  const [unchecked, setUnchecked] = useState<Set<string>>(new Set())
  const [scanErrors, setScanErrors] = useState<string[]>([])
  const [result, setResult] = useState<Awaited<ReturnType<typeof reclaimSpace>> | null>(null)
  const [working, setWorking] = useState(false)
  const workingRef = useRef(false)
  const active = useRef(false)
  useEffect(() => {
    active.current = true
    let cancelled = false
    void (async () => {
      const found: ScannedRow[] = []
      const failures: string[] = []
      for (const source of sources) {
        if (cancelled) return
        const current = () => !cancelled && source.current() && source.client.connected
        try {
          const items = await inspectReclaimSpace(source.client, source.tasks, source.selected(), current)
          if (!current()) throw new Error('The daemon connection changed.')
          found.push(...items.map((row) => ({ ...row, source, key: JSON.stringify([source.id, row.taskId]) })))
        } catch (cause) {
          failures.push(`${source.name ?? 'Local'}: ${cause instanceof Error ? cause.message : 'Could not scan.'}`)
        }
      }
      if (!cancelled) {
        setRows(found)
        setScanErrors(failures)
      }
    })()
    return () => { cancelled = true; active.current = false }
  }, [sources])
  const chosen = rows?.filter((row) => !unchecked.has(row.key)) ?? []
  const total = chosen.reduce((sum, row) =>
    sum + (row.scratch?.bytes ?? 0) + row.paths.reduce((bytes, path) => bytes + path.bytes, 0), 0)

  async function confirm() {
    if (!chosen.length || workingRef.current) return
    workingRef.current = true
    setWorking(true)
    const outcome = { bytes: 0, failures: [] as string[] }
    for (const source of sources) {
      const selectedRows = chosen.filter((row) => row.source === source)
      if (!selectedRows.length) continue
      const result = await reclaimSpace(source.client, selectedRows, source.selected,
        () => active.current && source.current() && source.client.connected)
      outcome.bytes += result.bytes
      outcome.failures.push(...result.failures.map((failure) => `${source.name ?? 'Local'}: ${failure}`))
    }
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
          {scanErrors.map((error, index) => <p role="alert" key={index}>{error}</p>)}
          {result ? <>
            <p role="status">Reclaimed {sizeLabel(result.bytes)}.</p>
            {result.failures.map((failure, index) => <p role="alert" key={index}>{failure}</p>)}
          </> : rows === null ? <p role="status">Scanning idle tasks…</p> : !rows.length
            ? <p>No reclaimable files found.</p>
            : rows.map((row) => <label key={row.key} className={styles.row}>
              <input type="checkbox" checked={!unchecked.has(row.key)} disabled={working}
                onChange={() => setUnchecked((current) => {
                  const next = new Set(current)
                  if (next.has(row.key)) next.delete(row.key)
                  else next.add(row.key)
                  return next
                })} />{' '}
              {row.title || 'Task'}{row.source.name ? ` · ${row.source.name}` : ''} · {sizeLabel((row.scratch?.bytes ?? 0) + row.paths.reduce((sum, path) => sum + path.bytes, 0))}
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

import type { WakuClient } from '@waku/client'
import { useEffect, useRef, useState } from 'react'
import styles from './git-panel.style'

type Snapshot = Extract<Awaited<ReturnType<WakuClient['request']>>, { type: 'workspace' }>['result']
type GitSnapshot = Extract<Snapshot, { type: 'gitPanel' }>['snapshot']

export function GitPanel({
  client,
  cwd,
  base,
  onClose,
}: {
  client: WakuClient
  cwd: string
  base: string | null
  onClose: () => void
}) {
  const [snapshot, setSnapshot] = useState<GitSnapshot>(null)
  const [loading, setLoading] = useState(true)
  const [error, setError] = useState<string | null>(null)
  const [actionError, setActionError] = useState<string | null>(null)
  const [selection, setSelection] = useState<{
    path: string
    staged: boolean
  } | null>(null)
  const [patch, setPatch] = useState<string | null>(null)
  const [revision, setRevision] = useState(0)
  const [pending, setPending] = useState(false)
  const busy = useRef(false)

  useEffect(() => {
    let active = true
    setLoading(true)
    setError(null)
    void client
      .request({
        type: 'workspace',
        operation: { type: 'inspectGitPanel', cwd, base },
      })
      .then((response) => {
        if (!active) return
        if (response.type !== 'workspace' || response.result.type !== 'gitPanel')
          throw new Error('Could not load Git status.')
        setSnapshot(response.result.snapshot)
        setLoading(false)
      })
      .catch((cause) => {
        if (active) {
          setError(cause instanceof Error ? cause.message : 'Could not load Git status.')
          setLoading(false)
        }
      })
    return () => {
      active = false
    }
  }, [client, cwd, base, revision])

  async function changeStage(path: string, staged: boolean) {
    if (busy.current) return
    busy.current = true
    setPending(true)
    setActionError(null)
    try {
      const response = await client.request({
        type: 'workspace',
        operation: { type: staged ? 'unstageFile' : 'stageFile', cwd, path },
      })
      if (response.type !== 'workspace' || response.result.type !== 'ack')
        throw new Error('Could not update staging.')
      setSelection(null)
    } catch (cause) {
      setActionError(cause instanceof Error ? cause.message : 'Could not update staging.')
    } finally {
      busy.current = false
      setPending(false)
      setRevision((value) => value + 1)
    }
  }

  useEffect(() => {
    if (!selection) return
    let active = true
    setPatch(null)
    setError(null)
    void client
      .request({
        type: 'workspace',
        operation: { type: 'fileDiff', cwd, ...selection },
      })
      .then((response) => {
        if (!active) return
        if (response.type !== 'workspace' || response.result.type !== 'reviewDiff')
          throw new Error('Could not load diff.')
        setPatch(response.result.data.patch)
      })
      .catch((cause) => {
        if (active) setError(cause instanceof Error ? cause.message : 'Could not load diff.')
      })
    return () => {
      active = false
    }
  }, [client, cwd, selection])

  return (
    <aside aria-label="Git" className={styles.panel}>
      <div className={styles.header}>
        <strong>{snapshot?.branch ?? 'Git'}</strong>
        <button
          type="button"
          disabled={loading || pending}
          onClick={() => setRevision((value) => value + 1)}
        >
          Refresh
        </button>
        <button type="button" onClick={onClose}>
          Close
        </button>
      </div>
      {loading && <p role="status">Loading changes…</p>}
      {error && <p role="alert">{error}</p>}
      {actionError && <p role="alert">{actionError}</p>}
      {!loading && !error && !snapshot && <p>No Git repository found.</p>}
      {snapshot &&
        (
          [
            ['Staged', snapshot.staged, true],
            ['Changes', snapshot.unstaged, false],
          ] as const
        ).map(([label, files, staged]) => (
          <section key={label}>
            <h3>
              {label} ({files.length})
            </h3>
            {files.map((file) => (
              <div className={styles.file} key={file.path}>
                <button
                  className={styles.row}
                  type="button"
                  onClick={() => setSelection({ path: file.path, staged })}
                >
                  <span>{file.status}</span>
                  <span>{file.path}</span>
                </button>
                <button
                  type="button"
                  disabled={pending || loading}
                  onClick={() => void changeStage(file.path, staged)}
                >
                  {staged ? 'Unstage' : 'Stage'}
                </button>
              </div>
            ))}
          </section>
        ))}
      {selection && (
        <section>
          <h3>{selection.path}</h3>
          {patch === null ? (
            !error && <p role="status">Loading diff…</p>
          ) : (
            <pre className={styles.patch}>{patch || 'No text diff available.'}</pre>
          )}
        </section>
      )}
    </aside>
  )
}

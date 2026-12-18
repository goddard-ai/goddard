import type { WakuClient } from '@waku/client'
import { useEffect, useState } from 'react'
import styles from './git-panel.style'

type WorkspaceResult = Extract<
  Awaited<ReturnType<WakuClient['request']>>,
  { type: 'workspace' }
>['result']
type Commit = Extract<WorkspaceResult, { type: 'commits' }>['entries'][number]
const pageSize = 30

export function GitHistory({
  client,
  cwd,
  revision,
}: {
  client: WakuClient
  cwd: string
  revision: number
}) {
  const [commits, setCommits] = useState<Commit[]>([])
  const [pages, setPages] = useState(1)
  const [hasMore, setHasMore] = useState(false)
  const [loading, setLoading] = useState(true)
  const [error, setError] = useState<string | null>(null)
  const [selected, setSelected] = useState<string | null>(null)
  const [patch, setPatch] = useState<string | null>(null)
  const selectedCommit = commits.find((commit) => commit.sha === selected)

  useEffect(() => {
    setPages(1)
    setSelected(null)
  }, [cwd, revision])
  useEffect(() => {
    let active = true
    setLoading(true)
    setError(null)
    void client
      .request({
        type: 'workspace',
        operation: { type: 'listCommits', cwd, skip: (pages - 1) * pageSize, limit: pageSize },
      })
      .then((response) => {
        if (!active) return
        if (response.type !== 'workspace' || response.result.type !== 'commits')
          throw new Error('Could not load Git history.')
        const entries = response.result.entries
        setCommits((previous) =>
          pages === 1
            ? entries
            : [
                ...previous,
                ...entries.filter((entry) => !previous.some((item) => item.sha === entry.sha)),
              ],
        )
        setHasMore(entries.length === pageSize)
        setLoading(false)
      })
      .catch((cause) => {
        if (active) {
          setError(cause instanceof Error ? cause.message : 'Could not load Git history.')
          setLoading(false)
        }
      })
    return () => {
      active = false
    }
  }, [client, cwd, revision, pages])

  useEffect(() => {
    if (!selected) return
    let active = true
    setPatch(null)
    setError(null)
    void client
      .request({ type: 'workspace', operation: { type: 'commitDiff', cwd, sha: selected } })
      .then((response) => {
        if (!active) return
        if (response.type !== 'workspace' || response.result.type !== 'reviewDiff')
          throw new Error('Could not load commit diff.')
        setPatch(response.result.data.patch)
      })
      .catch((cause) => {
        if (active) setError(cause instanceof Error ? cause.message : 'Could not load commit diff.')
      })
    return () => {
      active = false
    }
  }, [client, cwd, selected])

  return (
    <section>
      <h3>History</h3>
      {error && <p role="alert">{error}</p>}
      {commits.map((commit) => (
        <button
          className={styles.row}
          type="button"
          key={commit.sha}
          onClick={() => setSelected(commit.sha)}
        >
          <span>{commit.short_sha}</span>
          <span>{commit.subject}</span>
        </button>
      ))}
      {loading && <p role="status">Loading history…</p>}
      {hasMore && !loading && (
        <button type="button" onClick={() => setPages((value) => value + 1)}>
          Show more
        </button>
      )}
      {selected && (
        <section>
          <h3>{selectedCommit?.subject ?? `Commit ${selected.slice(0, 8)}`}</h3>
          {selectedCommit && (
            <div>
              <p>
                {selectedCommit.short_sha} · {selectedCommit.author} ·{' '}
                {new Date(selectedCommit.authored_at * 1000).toLocaleString()}
              </p>
              {selectedCommit.body && <pre className={styles.patch}>{selectedCommit.body}</pre>}
              <p>
                +{selectedCommit.additions} −{selectedCommit.deletions}
              </p>
            </div>
          )}
          {patch === null ? (
            !error && <p role="status">Loading diff…</p>
          ) : (
            <pre className={styles.patch}>{patch || 'No text diff available.'}</pre>
          )}
        </section>
      )}
    </section>
  )
}

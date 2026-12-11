import type { WakuClient, WorkingTreeEntry } from '@waku/client'
import { Input } from 'one/ui'
import { useEffect, useState } from 'react'
import styles from './project-picker.style'

type Directory = { path: string; parent: string | null; entries: WorkingTreeEntry[] }
export function ProjectPicker({
  client,
  onClose,
  onSelect,
}: {
  client: WakuClient
  onClose: () => void
  onSelect: (path: string) => Promise<void>
}) {
  const [path, setPath] = useState<string | null>(null)
  const [entered, setEntered] = useState('')
  const [directory, setDirectory] = useState<Directory | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [loading, setLoading] = useState(false)
  const [saving, setSaving] = useState(false)
  useEffect(() => {
    let active = true
    setLoading(true)
    setError(null)
    void client
      .request({ type: 'workspace', operation: { type: 'browseDirectory', path } })
      .then((response) => {
        if (!active) return
        if (response.type !== 'workspace' || response.result.type !== 'directory')
          throw new Error('Could not browse this folder.')
        setDirectory(response.result)
        setEntered(response.result.path)
      })
      .catch((cause) => {
        if (active)
          setError(cause instanceof Error ? cause.message : 'Could not browse this folder.')
      })
      .finally(() => {
        if (active) setLoading(false)
      })
    return () => {
      active = false
    }
  }, [client, path])
  return (
    <div className={styles.overlay}>
      <section
        role="dialog"
        aria-modal="true"
        aria-label="Add project"
        className={styles.dialog}
        onKeyDown={(event) => {
          if (event.key === 'Escape' && !saving) onClose()
        }}
      >
        <div>Add project</div>
        <Input
          autoFocus
          aria-label="Folder path"
          value={entered}
          onValueChange={setEntered}
          className={styles.input}
          onKeyDown={(event) => {
            if (event.key === 'Enter') {
              event.preventDefault()
              setPath(entered)
            }
          }}
        />
        {directory?.parent && (
          <button
            type="button"
            className={styles.row}
            disabled={loading}
            onClick={() => setPath(directory.parent)}
          >
            Parent folder
          </button>
        )}
        <div className={styles.list}>
          {directory?.entries
            .filter((entry) => entry.isDir)
            .map((entry) => (
              <button
                type="button"
                key={entry.absolutePath}
                className={styles.row}
                disabled={loading}
                onClick={() => setPath(entry.absolutePath)}
              >
                {entry.name}
              </button>
            ))}
        </div>
        {error && <div role="alert">{error}</div>}
        <div className={styles.actions}>
          <button className="retry-button" type="button" disabled={saving} onClick={onClose}>
            Cancel
          </button>
          <button
            className="retry-button"
            type="button"
            disabled={!directory || loading || saving || entered !== directory.path}
            onClick={() => {
              if (!directory) return
              setSaving(true)
              setError(null)
              void onSelect(directory.path)
                .catch((cause) =>
                  setError(cause instanceof Error ? cause.message : 'Could not add project.'),
                )
                .finally(() => setSaving(false))
            }}
          >
            Open project
          </button>
        </div>
      </section>
    </div>
  )
}

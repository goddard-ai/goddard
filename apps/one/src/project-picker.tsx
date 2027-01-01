import type { WakuClient } from '@waku/client'
import { Input } from 'one/ui'
import { useSnapshot } from 'onyxia/valtio'
import { useEffect, useMemo } from 'react'
import { createProjectBrowser } from './project-browser'
import styles from './project-picker.style'

export function ProjectPicker({
  client,
  onClose,
  onSelect,
}: {
  client: WakuClient
  onClose: () => void
  onSelect: (path: string, current: () => boolean) => Promise<void>
}) {
  const browser = useMemo(() => createProjectBrowser(client), [client])
  const { entered, directory, error, loading, saving } = useSnapshot(browser.state)
  useEffect(browser.listen, [browser])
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
          onValueChange={browser.edit}
          disabled={saving}
          className={styles.input}
          onKeyDown={(event) => {
            if (event.key === 'Enter') {
              event.preventDefault()
              void browser.browse(browser.state.entered)
            }
          }}
        />
        {directory?.parent && (
          <button
            type="button"
            className={styles.row}
            disabled={loading || saving}
            onClick={() => void browser.browse(directory.parent)}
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
                disabled={loading || saving}
                onClick={() => void browser.browse(entry.absolutePath)}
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
            onClick={() => void browser.open(onSelect)}
          >
            Open project
          </button>
        </div>
      </section>
    </div>
  )
}

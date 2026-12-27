import { DesktopLanguage } from './desktop-language'
import { useContext, useRef, useState } from 'react'
import { DesktopSidePanel } from './desktop-side-panel'
import type { GitFileTarget } from './git-file-content'
import { GitFilePreview } from './git-file-preview'
import { GitSyncConflict } from './git-sync-conflict'
import {
  pickerConflict,
  preparePickerResolution,
  syncCheckout,
  type PickerConflict,
} from './palette-sync'
import { remoteFinderEditorOwner } from './remote-file-finder'
import styles from './git-panel.style'

export function PickerConflictDialog({
  recovery,
  change,
  prepare,
  notify,
}: {
  recovery: PickerConflict
  change: (next: PickerConflict | null) => void
  prepare: (prompt: string, current: () => boolean) => Promise<void>
  notify: (message: string) => void
}) {
  const locale = useContext(DesktopLanguage)
  const { scope, target, record, conflict, canMerge } = recovery
  const [file, setFile] = useState<GitFileTarget | null>(null)
  const busy = useRef(false)
  const [retry, setRetry] = useState(0)
  function pending() {
    try {
      return pickerConflict(scope, target.cwd, localStorage)
    } catch {
      return null
    }
  }
  async function act(action: 'abort' | 'merge' | 'resolve') {
    if (busy.current) return
    busy.current = true
    try {
      if (action === 'resolve') {
        await preparePickerResolution(recovery, localStorage, prepare, locale)
        change(null)
        return
      }
      const result = await syncCheckout(scope, target, true, localStorage, { kind: action, record })
      change(result ? null : pending())
      if (result) notify(result)
    } catch (cause) {
      notify(cause instanceof Error ? cause.message : 'Could not recover the stopped sync.')
      if (pending()?.record === record) setRetry((value) => value + 1)
      else change(null)
    } finally {
      busy.current = false
    }
  }
  if (file && scope.current() && scope.client.connected)
    return (
      <DesktopSidePanel aria-label="Files" className={styles.panel}>
        <GitFilePreview
          client={scope.client}
          daemon={scope.daemon === 'local' ? 'local' : remoteFinderEditorOwner(scope.client)}
          cwd={target.cwd}
          taskId={recovery.checkout}
          workspaceRevision={0}
          target={file}
          onOpen={setFile}
          onClose={() => setFile(null)}
        />
      </DesktopSidePanel>
    )
  return (
    <GitSyncConflict
      key={retry}
      conflict={conflict}
      canMerge={canMerge}
      disabled={false}
      onFile={(path) => {
        if (pending()?.record !== record) {
          change(null)
          notify('The selected sync conflict changed.')
          return
        }
        setFile({ path, source: 'worktree' })
      }}
      onAction={(action) => void act(action)}
      onDismiss={() => change(null)}
    />
  )
}

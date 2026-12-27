import { DesktopLanguage } from './desktop-language'
import { useContext, useRef, useState } from 'react'
import { GitSyncConflict } from './git-sync-conflict'
import {
  pickerConflict,
  preparePickerResolution,
  syncCheckout,
  type PickerConflict,
} from './palette-sync'

export function PickerConflictDialog({
  recovery,
  change,
  prepare,
  notify,
}: {
  recovery: PickerConflict
  change: (next: PickerConflict | null) => void
  prepare: (prompt: string, current: () => boolean, recheck: () => Promise<void>) => Promise<void>
  notify: (message: string) => void
}) {
  const locale = useContext(DesktopLanguage)
  const { scope, target, record, conflict, canMerge } = recovery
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
  return (
    <GitSyncConflict
      key={retry}
      conflict={conflict}
      canMerge={canMerge}
      disabled={false}
      checkout={{
        client: scope.client,
        cwd: target.cwd,
        local: scope.daemon === 'local',
        current: () => {
          if (scope.current() && pending()?.record === record) return true
          change(null)
          notify('The selected sync conflict changed.')
          return false
        },
      }}
      onAction={(action) => void act(action)}
      onDismiss={() => change(null)}
    />
  )
}

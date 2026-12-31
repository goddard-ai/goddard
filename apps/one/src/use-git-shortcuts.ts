import type { WakuClient } from '@waku/client'
import { useEffect, useLayoutEffect, useMemo, useState } from 'react'
import { desktopShortcutProfile } from './desktop-shortcuts.macos'
import {
  gitShortcutProfile,
  gitShortcuts,
  gitControlKey,
  watchGitShortcutScope,
  type GitSurface,
} from './git-shortcuts'

const profiles = new Map<GitSurface, ReturnType<typeof gitShortcutProfile>>()

export function useGitShortcuts(surface: GitSurface, owner: unknown) {
  const [profile, setProfile] = useState(() => profiles.get(surface))
  useEffect(() => {
    const loaded = profiles.get(surface) ?? gitShortcutProfile(surface, desktopShortcutProfile())
    profiles.set(surface, loaded)
    setProfile(loaded)
  }, [surface])
  // A new checkout never inherits a partially entered chord.
  const shortcuts = useMemo(
    () => gitShortcuts(profile ?? { message: [], panel: [] }),
    [owner, profile],
  )
  useEffect(() => {
    window.addEventListener('blur', shortcuts.reset)
    return () => window.removeEventListener('blur', shortcuts.reset)
  }, [shortcuts])
  return shortcuts
}

export function useGitReviewShortcuts(
  surface: 'GitPanel' | 'CommitDialog',
  client: WakuClient,
  checkout: string,
  taskId: string | undefined,
  review: unknown,
) {
  const shortcuts = useGitShortcuts(surface, checkout)
  // Refreshing the review can change Commit into Push or Sync.
  useLayoutEffect(() => shortcuts.reset(), [shortcuts, taskId, review])
  useLayoutEffect(
    () => watchGitShortcutScope(client, checkout, shortcuts.reset),
    [client, checkout, shortcuts],
  )
  return shortcuts
}

export function gitControlShortcut(
  shortcuts: ReturnType<typeof gitShortcuts>,
  event: Parameters<typeof gitControlKey>[1] & {
    target: EventTarget | null
    nativeEvent: Pick<KeyboardEvent, 'isComposing'>
  },
  input = false,
) {
  return gitControlKey(
    shortcuts,
    event,
    event.nativeEvent.isComposing,
    !!(event.target as HTMLElement | null)?.closest('button, [role="button"]'),
    input,
  )
}

export function useGitModalKeys(
  owner: unknown,
  dismiss: () => void,
  confirm: () => void,
  surface: 'GitPanelModal' | 'PushBaseDialog' | 'ArchiveDialog' = 'GitPanelModal',
) {
  const shortcuts = useGitShortcuts(surface, owner)
  return {
    onBlur: shortcuts.reset,
    onKeyDown(event: React.KeyboardEvent<HTMLElement>) {
      const action = gitControlShortcut(shortcuts, event)
      if (!action) return
      event.preventDefault()
      event.stopPropagation()
      if (action === 'dismissModal' || action === 'dismissPush' || action === 'dismissArchive')
        dismiss()
      else if (action === 'confirmModal' || action === 'retryPush' || action === 'confirmArchive')
        confirm()
    },
  }
}

import { useEffect, useMemo, useState } from 'react'
import { desktopShortcutProfile } from './composer-shortcuts.macos'
import { gitShortcutProfile, gitShortcuts, gitModalKey, type GitSurface } from './git-shortcuts'

const profiles = new Map<GitSurface, ReturnType<typeof gitShortcutProfile>>()

export function useGitShortcuts(surface: GitSurface, owner: unknown) {
  const [profile, setProfile] = useState(() => profiles.get(surface))
  useEffect(() => {
    const loaded = profiles.get(surface) ?? gitShortcutProfile(surface, desktopShortcutProfile())
    profiles.set(surface, loaded)
    setProfile(loaded)
  }, [surface])
  // A new checkout never inherits a partially entered chord.
  return useMemo(() => gitShortcuts(profile ?? { message: [], panel: [] }), [owner, profile])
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
      const action = gitModalKey(
        shortcuts,
        event,
        event.nativeEvent.isComposing,
        !!(event.target as HTMLElement).closest('button, [role="button"]'),
      )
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

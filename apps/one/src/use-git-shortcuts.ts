import { useEffect, useMemo, useState } from 'react'
import { desktopShortcutProfile } from './composer-shortcuts.macos'
import { gitShortcutProfile, gitShortcuts } from './git-shortcuts'

type Surface = 'CommitDialog' | 'GitPanel'
const profiles = new Map<Surface, ReturnType<typeof gitShortcutProfile>>()

export function useGitShortcuts(surface: Surface, owner: string) {
  const [profile, setProfile] = useState(() => profiles.get(surface))
  useEffect(() => {
    const loaded = profiles.get(surface) ?? gitShortcutProfile(surface, desktopShortcutProfile())
    profiles.set(surface, loaded)
    setProfile(loaded)
  }, [surface])
  // A new checkout never inherits a partially entered chord.
  return useMemo(() => gitShortcuts(profile ?? { message: [], panel: [] }), [owner, profile])
}

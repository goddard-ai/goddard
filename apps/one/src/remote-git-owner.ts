import { useEffect, useState } from 'react'
import { pendingGitOperation } from './git-operation'

type StorageAccess = Pick<Storage, 'getItem' | 'setItem'>
export type RemoteGitOwnerState =
  'loading' | 'ready' | 'legacy' | 'other' | 'switchable' | 'busy' | 'unavailable'

function ownerKey(checkout: string) {
  return 'goddard.one.remote-git-owner.v1:' + checkout
}

function hasPending(storage: StorageAccess, checkout: string) {
  return ['pending-commit', 'pending-sync', 'legacy-landing'].some(
    (name) => storage.getItem(`goddard.one.${name}:${checkout}`) !== null,
  )
}

/** Keep existing journal keys; bind them before allowing a remote operation. */
export function claimRemoteGitOwner(
  storage: StorageAccess,
  checkout: string,
  scope: string,
  adoptLegacy = false,
): RemoteGitOwnerState {
  try {
    const key = ownerKey(checkout)
    const previous = storage.getItem(key)
    if (previous === scope) return 'ready'
    if (pendingGitOperation(checkout)) return 'busy'
    const pending = hasPending(storage, checkout)
    if (pending && previous !== null) return 'other'
    if (pending && !adoptLegacy) return 'legacy'
    if (previous !== null && !adoptLegacy) return 'switchable'
    storage.setItem(key, scope)
    if (storage.getItem(key) !== scope) return 'unavailable'
    return 'ready'
  } catch {
    return 'unavailable'
  }
}

export function remoteGitOwnerMatches(storage: StorageAccess, checkout: string, scope: string) {
  try {
    return storage.getItem(ownerKey(checkout)) === scope
  } catch {
    return false
  }
}

/** Resolve outside render; keep old callbacks fenced if ownership changes. */
export function useRemoteGitOwner(checkout: string | null, scope: string | null) {
  const [value, setValue] = useState<{
    checkout: string
    scope: string
    state: RemoteGitOwnerState
  } | null>(null)
  useEffect(() => {
    if (!checkout || !scope) return
    let active = true
    const update = () => {
      let state: RemoteGitOwnerState = 'unavailable'
      try {
        state = claimRemoteGitOwner(localStorage, checkout, scope)
      } catch {}
      if (active)
        setValue((old) =>
          old?.checkout === checkout && old.scope === scope && old.state === state
            ? old
            : { checkout, scope, state },
        )
    }
    update()
    const timer = setInterval(update, 2000)
    return () => {
      active = false
      clearInterval(timer)
    }
  }, [checkout, scope])
  const state = value?.checkout === checkout && value.scope === scope ? value.state : 'loading'
  function current() {
    try {
      return !!checkout && !!scope && remoteGitOwnerMatches(localStorage, checkout, scope)
    } catch {
      return false
    }
  }
  function adoptLegacy() {
    if (!checkout || !scope) return
    let state: RemoteGitOwnerState = 'unavailable'
    try {
      state = claimRemoteGitOwner(localStorage, checkout, scope, true)
    } catch {}
    setValue({ checkout, scope, state })
  }
  return { state, current, adoptLegacy }
}

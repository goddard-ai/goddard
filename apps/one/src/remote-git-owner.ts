import { useEffect, useState } from 'react'
import { pendingGitOperation } from './git-operation'

type StorageAccess = Pick<Storage, 'getItem' | 'setItem' | 'key' | 'length'>
export type RemoteGitOwnerState =
  'loading' | 'ready' | 'legacy' | 'other' | 'switchable' | 'busy' | 'unavailable'

function ownerKey(checkout: string) {
  return 'goddard.one.remote-git-owner.v1:' + checkout
}

function receiptOwnerKey(checkout: string) {
  return 'goddard.one.remote-git-receipt-owner.v1:' + checkout
}

function hasPendingReceipts(storage: StorageAccess, checkout: string) {
  const pair: unknown = JSON.parse(checkout)
  if (!Array.isArray(pair) || pair.length !== 2 || !pair.every((item) => typeof item === 'string'))
    throw new Error('Invalid remote Git checkout.')
  const prefix = 'goddard.one.landing-receipt.v1:'
  for (let i = 0; i < storage.length; i++) {
    const key = storage.key(i)
    if (!key?.startsWith(prefix)) continue
    const parts: unknown = JSON.parse(key.slice(prefix.length))
    if (
      !Array.isArray(parts) ||
      parts.length !== 3 ||
      !parts.every((item) => typeof item === 'string')
    )
      throw new Error('Invalid landing receipt scope.')
    if (parts[0] === pair[0] && parts[2] === pair[1] && storage.getItem(key) !== null) return true
  }
  return false
}

function hasPending(storage: StorageAccess, checkout: string) {
  return (
    ['pending-commit', 'pending-sync', 'legacy-landing'].some(
      (name) => storage.getItem(`goddard.one.${name}:${checkout}`) !== null,
    ) || hasPendingReceipts(storage, checkout)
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
    const receiptKey = receiptOwnerKey(checkout)
    const previous = storage.getItem(key)
    const receiptOwner = storage.getItem(receiptKey)
    if (previous === scope) {
      if (receiptOwner === scope) return 'ready'
      if (pendingGitOperation(checkout)) return 'busy'
      if (hasPendingReceipts(storage, checkout)) {
        if (receiptOwner !== null) return 'other'
        if (!adoptLegacy) return 'legacy'
      }
      storage.setItem(receiptKey, scope)
      return storage.getItem(receiptKey) === scope && storage.getItem(key) === scope
        ? 'ready'
        : 'unavailable'
    }
    if (pendingGitOperation(checkout)) return 'busy'
    const pending = hasPending(storage, checkout)
    if (pending && previous !== null) return 'other'
    if (pending && receiptOwner !== null && receiptOwner !== scope) return 'other'
    if (pending && !adoptLegacy) return 'legacy'
    if (previous !== null && !adoptLegacy) return 'switchable'
    storage.setItem(key, scope)
    if (storage.getItem(key) !== scope) return 'unavailable'
    storage.setItem(receiptKey, scope)
    return storage.getItem(receiptKey) === scope && storage.getItem(key) === scope
      ? 'ready'
      : 'unavailable'
  } catch {
    return 'unavailable'
  }
}

export function remoteGitOwnerMatches(storage: StorageAccess, checkout: string, scope: string) {
  try {
    return (
      storage.getItem(ownerKey(checkout)) === scope &&
      storage.getItem(receiptOwnerKey(checkout)) === scope
    )
  } catch {
    return false
  }
}

export function remoteGitPushAllowed(storage: StorageAccess, checkout: string, scope: string) {
  try {
    return (
      remoteGitOwnerMatches(storage, checkout, scope) &&
      ['pending-commit', 'pending-sync', 'legacy-landing'].every(
        (name) => storage.getItem(`goddard.one.${name}:${checkout}`) === null,
      )
    )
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

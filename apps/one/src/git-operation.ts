import type { WakuClient } from '@waku/client'

// A panel can unmount while its daemon request still owns the recovery journal.
const operations = new Map<string, Promise<void>>()

export function pendingGitOperation(checkout: string) {
  return operations.get(checkout)
}

export function beginGitOperation(checkout: string) {
  if (operations.has(checkout)) return null
  let finish!: () => void
  const pending = new Promise<void>((resolve) => {
    finish = resolve
  })
  operations.set(checkout, pending)
  return () => {
    if (operations.get(checkout) !== pending) return
    operations.delete(checkout)
    finish()
  }
}

type Panel = { available: () => boolean; changing: (pending: boolean) => void }
const panels = new Map<string, Panel>()
export function registerGitPanel(checkout: string, panel: Panel) {
  panels.set(checkout, panel)
  return () => {
    if (panels.get(checkout) === panel) panels.delete(checkout)
  }
}
export function gitPanelFor(checkout: string) {
  return panels.get(checkout)
}

export function watchGitCheckout(client: WakuClient, activeCheckout: () => boolean) {
  let interrupted = false
  const stop = client.subscribeConnectionState((state) => {
    if (state !== 'connected') interrupted = true
  })
  return {
    current: () => !interrupted && activeCheckout(),
    interrupted: () => interrupted,
    stop,
  }
}

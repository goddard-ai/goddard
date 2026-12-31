import type { WakuClient } from '@waku/client'

export const commitStatus = {
  generate: 'commit.generating_message',
  commit: 'commit.committing',
  both: 'commit.committing_and_pushing',
  push: 'commit.pushing',
} as const

type Operation = { done: Promise<void>; action?: keyof typeof commitStatus }

// A panel can unmount while its daemon request still owns the recovery journal.
const operations = new Map<string, Operation>()

const observers = new Map<string, Set<() => void>>()

export function watchGitOperation(checkout: string, listener: () => void) {
  const listeners = observers.get(checkout) ?? new Set()
  observers.set(checkout, listeners)
  listeners.add(listener)
  return () => {
    listeners.delete(listener)
    if (!listeners.size) observers.delete(checkout)
  }
}

export function pendingGitOperation(checkout: string) {
  return operations.get(checkout)?.done
}

export function gitOperationState(checkout: string): Readonly<Operation> | undefined {
  return operations.get(checkout)
}

export function beginGitOperation(checkout: string, action?: Operation['action']) {
  if (operations.has(checkout)) return null
  let finish!: () => void
  const pending = new Promise<void>((resolve) => {
    finish = resolve
  })
  operations.set(checkout, { done: pending, action })
  observers.get(checkout)?.forEach((listener) => listener())
  return () => {
    if (operations.get(checkout)?.done !== pending) return
    operations.delete(checkout)
    finish()
    observers.get(checkout)?.forEach((listener) => listener())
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

// Another window can leave a recovery record while this one awaits a
// daemon read. Sync compares its own changing record in runGitSync.
export function requireClearGitJournal(
  storage: Pick<Storage, 'getItem'>,
  checkout: string,
  operation: 'sync' | 'change' = 'change',
) {
  if (
    storage.getItem('goddard.one.pending-commit:' + checkout) !== null ||
    (operation !== 'sync' && storage.getItem('goddard.one.pending-sync:' + checkout) !== null)
  ) throw new Error('Check the checkout and pending Git operations.')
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

// A detached panel may belong to another task or host. Keep daemon errors,
// paths, commit messages and private task titles out of global notifications.
const recoveryHints = {
  push: 'Push was not confirmed. Check the remote before retrying.',
  commit: 'Commit was not confirmed. Check Git history before retrying.',
  sync: 'Sync was not confirmed. Check the checkout before continuing.',
  resolution: 'Could not prepare the resolution draft. Check the Git panel before retrying.',
  conflict: 'Sync stopped on conflicts. Open the Git panel to review the files.',
  staging: 'Staging could not be confirmed. Check the index before continuing.',
  discard: 'Discard could not be confirmed. Check the file before retrying.',
  ignore: 'The ignore rule could not be confirmed. Check .gitignore before retrying.',
  fetch: 'Fetch was not confirmed. Check the upstream status.',
}

export type GitRecoveryIssue = keyof typeof recoveryHints

export function gitRecoveryWarning(
  issue: GitRecoveryIssue,
  task: { title: string; incognito?: boolean | null } | null,
  remote: boolean,
) {
  if (!task) return `${remote ? 'Remote terminal' : 'Terminal'} — ${recoveryHints[issue]}`
  const title = task.incognito ? null : task.title.trim()
  const owner = remote ? 'Remote task' : 'Task'
  return `${title ? `${owner} “${title}”` : owner} — ${recoveryHints[issue]}`
}

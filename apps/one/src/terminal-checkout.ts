import type { WakuClient } from '@waku/client'
import {
  applyTerminalShellEvent,
  type TerminalShellEvent,
  type TerminalShellState,
} from './terminal-shell-state'

export const checkoutCommands = [
  [
    'primary',
    'terminal.go_to_primary_checkout',
    'terminal cd git repository root primary checkout',
  ],
  [
    'previous',
    'terminal.go_to_previous_worktree',
    'terminal cd previous last worktree checkout back',
  ],
  [
    'default',
    'terminal.go_to_default_checkout',
    'terminal cd default branch main master checkout worktree',
  ],
] as const
export type CheckoutTarget = (typeof checkoutCommands)[number][0]
export type TerminalActions = {
  restoreFocus(): void
  copyScrollback(): void
  navigate(target: CheckoutTarget): void
  split(down: boolean): void
}

// A reconnect can reuse the pane ID for a different native renderer.
export function captureTerminalFocus(
  panes: ReadonlyMap<string, Pick<TerminalActions, 'restoreFocus'>>,
  id: string,
) {
  const origin = panes.get(id)
  return () => {
    if (origin && panes.get(id) === origin) origin.restoreFocus()
  }
}

async function resolveCheckout(
  client: WakuClient,
  cwd: string,
  target: CheckoutTarget,
  previous?: string,
) {
  const identity = await client.request({
    type: 'workspace',
    operation: { type: 'inspectBranchMetadata', cwd, identity_only: false },
  })
  if (
    identity.type !== 'workspace' ||
    identity.result.type !== 'branchMetadata' ||
    !identity.result.snapshot
  )
    throw new Error('terminal is not in a Git checkout')
  const metadata = identity.result.snapshot
  const source = metadata.repository
  if (target === 'previous') {
    if (!previous) throw new Error('no previous worktree for this terminal')
    return { source, destination: previous }
  }
  const response = await client.request({
    type: 'workspace',
    operation: { type: 'listWorktrees', cwd, skip_status: true },
  })
  if (
    response.type !== 'workspace' ||
    response.result.type !== 'repoWorktrees' ||
    !response.result.entries
  )
    throw new Error('could not list worktrees')
  const entries = response.result.entries
  if (target === 'primary') {
    const destination = entries.find((entry) => entry.isMain)?.path
    if (!destination) throw new Error('no primary checkout is available')
    return { source, destination }
  }
  // The generic default_branch can be the current feature branch.
  const branch =
    metadata.remote_default ??
    ['main', 'master'].find((name) => metadata.branches.some((entry) => entry.name === name))
  if (!branch) throw new Error('could not determine the default branch')
  const destination = entries.find((entry) => entry.branch === branch)?.path
  if (!destination) throw new Error(`no existing checkout of default branch ${branch}`)
  return { source, destination }
}

export class TerminalCheckout {
  private pending?: { source: string; destination: string }
  private revision = 0

  constructor(
    private client: WakuClient,
    private shell: TerminalShellState,
  ) {}

  // Detect completion here, before React batches a begin and end from the
  // same PTY chunk. An unmatched shell startup prompt is not a command.
  observe(event: TerminalShellEvent) {
    const before = this.shell
    if (event.type === 'cwd' && event.path !== before.workingDirectory) {
      this.revision++
      const pending = this.pending
      this.pending = undefined
      // Only a confirmed palette switch updates the pane's return path.
      if (pending?.destination === event.path && pending.source !== event.path)
        event = { ...event, previousCheckout: pending.source }
    }
    this.shell = applyTerminalShellEvent(before, event)
    const completed =
      event.type === 'command-exit' ||
      (event.type === 'end' && before.running && !this.shell.running)
    return { event, completed }
  }

  invalidate() {
    this.revision++
    this.pending = undefined
  }

  async prepare(
    target: CheckoutTarget,
    mode: () => Promise<unknown>,
    write: (data: string) => Promise<void>,
  ) {
    const revision = ++this.revision
    const cwd = this.shell.workingDirectory
    const checkout = await resolveCheckout(this.client, cwd, target, this.shell.previousCheckout)
    const promptMode = async () => {
      const currentMode = await mode()
      if (revision !== this.revision) throw new Error('Terminal directory changed; try again')
      if (this.shell.running) throw new Error('terminal is not at an idle shell prompt')
      if (currentMode === 'alternate') throw new Error('terminal is running a full-screen program')
      if (currentMode !== 'plain' && currentMode !== 'bracketed')
        throw new Error('terminal is not connected')
      return currentMode
    }
    return async () => {
      await promptMode()
      const path = checkout.destination
      if (/\p{Cc}/u.test(path)) throw new Error('checkout path contains control characters')
      if (cwd === path) return
      const command = "cd -- '" + path.replaceAll("'", "'\\''") + "'"
      await write('\x03')
      const currentMode = await promptMode()
      this.pending = checkout
      try {
        await write(currentMode === 'bracketed' ? '\x1b[200~' + command + '\x1b[201~' : command)
        if (revision === this.revision) await write('\r')
      } catch (error) {
        this.pending = undefined
        throw error
      }
    }
  }
}

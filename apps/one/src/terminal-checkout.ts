import type { WakuClient } from '@waku/client'
import { applyTerminalShellEvent, type TerminalShellState } from './terminal-shell-state'

export const checkoutCommands = [
  [
    'primary',
    'Terminal: Go to primary .git checkout root',
    'terminal cd git repository root primary checkout',
  ],
  [
    'previous',
    'Terminal: Go to previous worktree',
    'terminal cd previous last worktree checkout back',
  ],
  [
    'default',
    'Terminal: Go to default branch checkout',
    'terminal cd default branch main master checkout worktree',
  ],
] as const
export type CheckoutTarget = (typeof checkoutCommands)[number][0]
export type TerminalActions = {
  copyScrollback(): void
  navigate(target: CheckoutTarget): void
  split(down: boolean): void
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
  private shell: TerminalShellState
  private pending?: { source: string; destination: string }
  private previous?: string
  private revision = 0

  constructor(
    private client: WakuClient,
    cwd: string,
  ) {
    this.shell = { workingDirectory: cwd, running: false, lastExit: null }
  }

  // Detect completion here, before React batches a begin and end from the
  // same PTY chunk. An unmatched shell startup prompt is not a command.
  observe(event: Parameters<typeof applyTerminalShellEvent>[1]): boolean {
    const before = this.shell
    this.shell = applyTerminalShellEvent(before, event)
    if (before.workingDirectory === this.shell.workingDirectory)
      return event.type === 'command-exit' || (event.type === 'end' && before.running && !this.shell.running)
    this.revision++
    if (
      this.pending?.destination === this.shell.workingDirectory &&
      this.pending.source !== this.pending.destination
    )
      this.previous = this.pending.source
    this.pending = undefined
    return false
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
    const checkout = await resolveCheckout(this.client, cwd, target, this.previous)
    return async () => {
      const currentMode = await mode()
      if (revision !== this.revision) throw new Error('Terminal directory changed; try again')
      if (this.shell.running) throw new Error('terminal is not at an idle shell prompt')
      if (currentMode === 'alternate') throw new Error('terminal is running a full-screen program')
      if (currentMode !== 'plain' && currentMode !== 'bracketed')
        throw new Error('terminal is not connected')
      const path = checkout.destination
      if (/\p{Cc}/u.test(path)) throw new Error('checkout path contains control characters')
      if (cwd === path) return
      const command = "cd -- '" + path.replaceAll("'", "'\\''") + "'"
      await write('\x03')
      if (revision !== this.revision || this.shell.running)
        throw new Error('terminal changed during navigation')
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

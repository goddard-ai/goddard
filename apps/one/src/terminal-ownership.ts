export type DetachedTerminalReason = 'workspace-changed' | 'task-removed'

/** Keep a running shell at its spawn directory when its task moves or disappears. */
export function reconcileTerminalOwnership<
  T extends { owner?: string; cwd: string; detached?: DetachedTerminalReason },
>(terminals: T[], workspaces: ReadonlyMap<string, string | null>): T[] {
  let changed = false
  const next = terminals.map((terminal) => {
    if (!terminal.owner || terminal.detached) return terminal
    const exists = workspaces.has(terminal.owner)
    const workspace = workspaces.get(terminal.owner)
    const reason = !exists
      ? 'task-removed'
      : workspace && workspace !== terminal.cwd
        ? 'workspace-changed'
        : null
    if (!reason) return terminal
    changed = true
    return { ...terminal, detached: reason as DetachedTerminalReason }
  })
  return changed ? next : terminals
}

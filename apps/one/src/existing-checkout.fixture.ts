/** Workspace preflight replies for prompt fixtures with a checkout already on disk. */
export function existingCheckoutReply(command: { type: string; operation?: { type: string } }) {
  if (command.type !== 'workspace') return
  if (command.operation?.type === 'hasRef')
    return { type: 'workspace', result: { type: 'bool', value: false } }
  if (command.operation?.type === 'ensureWorktree')
    return { type: 'workspace', result: { type: 'worktreeEnsured', created: false, branch: null } }
}

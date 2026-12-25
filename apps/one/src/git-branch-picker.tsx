import type { AgentSession, WakuClient } from '@waku/client'
import { hasTaskStarted } from './git-base'
import { beginGitOperation } from './git-operation'
import { Input } from 'one/ui'
import { useEffect, useRef, useState } from 'react'

type Result = Extract<Awaited<ReturnType<WakuClient['request']>>, { type: 'workspace' }>['result']
type Branches = Extract<Result, { type: 'branches' }>['snapshot']

export function GitBranchPicker({
  client,
  cwd,
  checkoutKey,
  task,
  disabled,
  revision,
  onChanged,
  onPendingChange,
}: {
  client: WakuClient
  cwd: string
  checkoutKey: string
  task: AgentSession
  disabled: boolean
  revision: number
  onChanged: () => void
  onPendingChange: (pending: boolean) => void
}) {
  const [snapshot, setSnapshot] = useState<Branches>(null)
  const [pending, setPending] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [creating, setCreating] = useState(false)
  const [name, setName] = useState('')
  const [resetBase, setResetBase] = useState<string | null>(null)
  const active = useRef(true)
  useEffect(() => {
    active.current = true
    return () => {
      active.current = false
    }
  }, [])
  useEffect(() => {
    let active = true
    setSnapshot(null)
    void client
      .request({ type: 'workspace', operation: { type: 'inspectBranches', cwd } })
      .then((response) => {
        if (!active) return
        if (response.type !== 'workspace' || response.result.type !== 'branches')
          throw new Error('Could not load branches.')
        setSnapshot(response.result.snapshot)
      })
      .catch((cause) => {
        if (active) setError(cause instanceof Error ? cause.message : 'Could not load branches.')
      })
    return () => {
      active = false
    }
  }, [client, cwd, revision])

  async function checkout(branch: string, create = false, reset = false) {
    branch = branch.trim()
    if (
      pending || disabled || !snapshot || !branch || branch === snapshot.current ||
      (reset && snapshot.current == null && task.workspace?.kind === 'worktree' &&
        branch === task.workspace.baseBranch)
    ) return
    const finish = beginGitOperation(checkoutKey)
    if (!finish) return
    onPendingChange(true)
    setPending(true)
    setError(null)
    let changed = false
    let attempted = false
    try {
      const state = await client.request({ type: 'loadTaskState' })
      if (state.type !== 'taskState') throw new Error('Could not load task state.')
      const current = state.sessions.find((item) => item.id === task.id)
      if (
        !current ||
        current.metadata_revision !== task.metadata_revision ||
        ['connecting', 'working', 'waiting', 'background'].includes(current.status)
      )
        throw new Error('The task changed or is running. Refresh and try again.')
      const workspace = current.workspace
      if (
        workspace?.kind === 'worktree'
          ? workspace.path !== cwd ||
            !!workspace.adoptedBy ||
            (reset ? hasTaskStarted(current) : !create && !hasTaskStarted(current))
          : (workspace != null && workspace.kind !== 'local') ||
            state.projects.find((project) => project.id === current.project_id)?.path !== cwd
      )
        throw new Error('The task workspace changed. Refresh and try again.')
      if (!active.current) return
      attempted = true
      const response = await client.request({
        type: 'workspace',
        operation: reset
          ? { type: 'resetWorktree', path: cwd, base_ref: branch }
          : { type: 'checkoutBranch', cwd, branch, create },
      })
      if (response.type !== 'workspace' || response.result.type !== 'branchChanged')
        throw new Error('Could not confirm the branch change.')
      changed = true
      if (workspace?.kind === 'worktree') {
        const previous = {
          type: 'workspace' as const,
          workspace,
          moved_from: current.workspace_moved_from ?? null,
        }
        const saved = await client.request({
          type: 'applySidebarIntent',
          intent: {
            client_id: crypto.randomUUID(),
            generation: 1,
            operation_id: crypto.randomUUID(),
            expected_revision: current.metadata_revision ?? 0,
            expected: { type: 'task', id: current.id, edit: previous },
            edit: {
              type: 'task',
              id: current.id,
              edit: {
                ...previous,
                workspace: reset
                  ? { ...workspace, branch: null, baseBranch: branch }
                  : { ...workspace, branch: response.result.snapshot.current },
              },
            },
          },
        })
        if (saved.type !== 'sidebarIntent' || saved.result.type !== 'task')
          throw new Error('The task metadata was not updated.')
      }
      setCreating(false)
      setName('')
      setResetBase(null)
      onChanged()
    } catch (cause) {
      setError(
        `${changed ? 'Branch changed, but task metadata may be out of date. ' : attempted ? 'The checkout may have changed. Check its current branch before retrying. ' : ''}${cause instanceof Error ? cause.message : 'Could not change branches.'}`,
      )
      onChanged()
    } finally {
      finish()
      setPending(false)
      onPendingChange(false)
    }
  }

  const selectingBase = task.workspace?.kind === 'worktree' && !hasTaskStarted(task)
  const unavailable =
    disabled || pending || ['connecting', 'working', 'waiting', 'background'].includes(task.status)
  const creationUnavailable =
    disabled || pending || ['connecting', 'working', 'waiting', 'background'].includes(task.status)
  return (
    <div>
      <label>
        Branch{' '}
        <select
          aria-label="Branch"
          value={
            selectingBase
              ? (snapshot?.current ??
                (task.workspace?.kind === 'worktree' ? task.workspace.baseBranch : null) ??
                '')
              : (snapshot?.current ?? '')
          }
          disabled={unavailable || !snapshot}
          onChange={(event) =>
            selectingBase ? setResetBase(event.target.value) : void checkout(event.target.value)
          }
        >
          {!snapshot?.current && (
            <option value="" disabled>
              {snapshot?.detached_head ?? 'Detached HEAD'}
            </option>
          )}
          {snapshot?.branches.map((branch) => (
            <option
              key={branch.name}
              value={branch.name}
              disabled={!selectingBase && branch.checked_out_elsewhere}
            >
              {branch.name}
            </option>
          ))}
        </select>
      </label>
      {resetBase && (
        <div
          role="dialog"
          aria-label="Change worktree base"
          onKeyDown={(event) => {
            if (event.key === 'Escape') setResetBase(null)
          }}
        >
          <p>
            Change the worktree base to {resetBase}? This discards uncommitted changes in the
            worktree.
          </p>
          <button
            type="button"
            disabled={unavailable}
            onClick={() => void checkout(resetBase, false, true)}
          >
            Discard changes and change base
          </button>
          <button type="button" disabled={pending} onClick={() => setResetBase(null)}>
            Cancel
          </button>
        </div>
      )}
      {!creating ? (
        <button
          type="button"
          disabled={creationUnavailable || !snapshot}
          onClick={() => setCreating(true)}
        >
          New branch
        </button>
      ) : (
        <div>
          <Input
            aria-label="New branch name"
            value={name}
            onValueChange={setName}
            disabled={creationUnavailable}
            onKeyDown={(event) => {
              if (event.key === 'Escape') setCreating(false)
              if (event.key === 'Enter' && !event.nativeEvent.isComposing) {
                event.preventDefault()
                void checkout(name, true)
              }
            }}
          />
          <button
            type="button"
            disabled={creationUnavailable || !name.trim()}
            onClick={() => void checkout(name, true)}
          >
            Create branch
          </button>
          <button type="button" disabled={pending} onClick={() => setCreating(false)}>
            Cancel
          </button>
        </div>
      )}
      {pending && <span role="status">Switching branch…</span>}
      {error && <p role="alert">{error}</p>}
    </div>
  )
}

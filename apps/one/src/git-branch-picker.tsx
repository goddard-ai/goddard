import { applyBranchChoice, branchBusy, inspectBranches } from './branch-choice'
import type { AgentSession, WakuClient } from '@waku/client'
import { picksWorktreeBase } from './git-base'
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
    void inspectBranches(client, cwd)
      .then((snapshot) => {
        if (active) setSnapshot(snapshot)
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
      pending ||
      disabled ||
      !snapshot ||
      !branch ||
      branch === snapshot.current ||
      (reset &&
        snapshot.current == null &&
        task.workspace?.kind === 'worktree' &&
        branch === task.workspace.baseBranch)
    )
      return
    const finish = beginGitOperation(checkoutKey)
    if (!finish) return
    onPendingChange(true)
    setPending(true)
    setError(null)
    try {
      await applyBranchChoice(
        client,
        task,
        cwd,
        {
          kind: 'branch',
          name: branch,
          mode: reset ? 'reset' : create ? 'create' : 'checkout',
        },
        false,
        () => active.current,
      )
      setCreating(false)
      setName('')
      setResetBase(null)
      onChanged()
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : 'Could not change branches.')
      onChanged()
    } finally {
      finish()
      setPending(false)
      onPendingChange(false)
    }
  }

  const selectingBase = picksWorktreeBase(task)
  const unavailable = disabled || pending || branchBusy(task.status)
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
        <button type="button" disabled={unavailable || !snapshot} onClick={() => setCreating(true)}>
          New branch
        </button>
      ) : (
        <div>
          <Input
            aria-label="New branch name"
            value={name}
            onValueChange={setName}
            disabled={unavailable}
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
            disabled={unavailable || !name.trim()}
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

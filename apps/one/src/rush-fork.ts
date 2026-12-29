import { useState } from 'react'
import { proxy, useSnapshot } from 'onyxia/valtio'
import type { rushCheckout } from './rush-checkout'
import type { RushTarget } from './rush-attention'
import type { RemoteWorkspace } from './remote-workspace-mount'
import type { forkResponse } from './response-fork'
import { useForkRecovery } from './use-fork-recovery'

export type RushForkVisit = {
  current: () => boolean
  recovery: ReturnType<typeof useForkRecovery>
  dismiss: () => void
}

export type RushForkOwner =
  | {
      kind: 'local'
      scope: string | null
      busy: boolean
      checking: boolean
      notice?: string
      fork: (target: Parameters<typeof forkResponse>[2], visit: RushForkVisit) => void
      check: (visit: RushForkVisit) => void
      clear: () => void
    }
  | {
      kind: 'remote'
      workspace: RemoteWorkspace
      hostId: string
      open: (task: { id: string; project_id: string }) => Promise<boolean>
    }

const empty = proxy({
  pending: {} as Record<string, boolean>,
  checking: {} as Record<string, boolean>,
  notices: {} as Record<string, string>,
})

export function useRushFork(
  { task, client, identity }: RushTarget,
  owner: RushForkOwner,
  remoteScope: string | null,
  current: () => boolean,
  checkout: ReturnType<typeof rushCheckout>,
  dismiss: () => void,
) {
  const recovery = useForkRecovery(
    owner.kind === 'local' ? owner.scope : remoteScope,
    task.id,
    !!task.incognito,
  )
  const forks = owner.kind === 'remote' ? owner.workspace.catalogs.forks : null
  const state = useSnapshot(forks?.state ?? empty)
  const key = forks?.key(identity, task.id) ?? ''
  const busy = owner.kind === 'local' ? owner.busy : !!state.pending[key]
  const checking = owner.kind === 'local' ? owner.checking : !!state.checking[key]
  const notice = owner.kind === 'local' ? owner.notice : state.notices[key]
  const [error, setError] = useState<string>()
  const forking = busy || !recovery.ready || !!recovery.pending
  return {
    forking,
    forkNotice: error ?? notice,
    forkRecoveryPending: !!recovery.pending,
    forkRecoveryError: recovery.error,
    forkRecoveryBusy: busy,
    forkRecoveryChecking: checking,
    onCheckForkRecovery: client.responseForkReceiptsAvailable
      ? () => {
          if (!current() || !recovery.pending || busy || checking) return
          setError(undefined)
          if (owner.kind === 'local') owner.check({ current, recovery, dismiss })
          else
            void owner.workspace.catalogs.forks.check(
              owner.hostId,
              identity,
              task.id,
              recovery.pending,
              recovery,
              current,
            )
        }
      : undefined,
    onClearForkRecovery() {
      if (!current() || !recovery.pending || busy || checking) return
      try {
        recovery.clear(recovery.pending)
        if (owner.kind === 'local') owner.clear()
        else owner.workspace.catalogs.forks.clearNotice(identity, task.id)
        setError(undefined)
      } catch {
        setError('Could not clear fork recovery. Check local storage and retry.')
      }
    },
    onFork: !checkout
      ? undefined
      : (turnCount: number, turnId: string, historyGeneration: number) => {
          const visiting = () => current() && checkout.current()
          if (!visiting() || forking) return
          const target = { turnCount, turnId, historyGeneration }
          if (owner.kind === 'local') owner.fork(target, { current: visiting, recovery, dismiss })
          else
            void owner.workspace.catalogs.forks.fork(
              owner.hostId,
              identity,
              task.id,
              target,
              recovery,
              {
                current: visiting,
                async open(child) {
                  const opened = await owner.open(child)
                  if (opened) dismiss()
                  return opened
                },
              },
            )
        },
  }
}

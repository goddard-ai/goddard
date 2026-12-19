import type { AgentSession, ProviderKind, WakuClient } from '@waku/client'
import { WorktreeBasePicker } from './worktree-base-picker'
import styles from './desktop-home.style'
export function NewTaskOptions({
  draftTask,
  setDraftTask,
  connectedClient,
  projectPath,
  disabled,
}: {
  draftTask: AgentSession
  setDraftTask: (
    update: AgentSession | ((current: AgentSession | null) => AgentSession | null),
  ) => void
  connectedClient: WakuClient | null
  projectPath?: string
  disabled: boolean
}) {
  return (
    <div className={styles.newTaskOptions}>
      <label>
        Provider{' '}
        <select
          aria-label="Provider"
          value={draftTask.provider}
          disabled={disabled}
          onChange={(event) =>
            setDraftTask({
              ...draftTask,
              provider: event.target.value as ProviderKind,
              model: null,
              reasoning_effort: null,
              service_tier: null,
              context_window: null,
            })
          }
        >
          {(
            [
              'codex',
              'claude',
              'copilot',
              'cursor',
              'openCode',
              'amp',
              'antigravity',
              'deepSeek',
              'devin',
              'droid',
              'fx',
              'goose',
              'grok',
              'kimi',
              'muse',
              'ohMyPi',
              'pi',
            ] as ProviderKind[]
          ).map((provider) => (
            <option key={provider} value={provider}>
              {provider}
            </option>
          ))}
        </select>
      </label>
      <label>
        Workspace{' '}
        <select
          aria-label="Workspace"
          value={draftTask.workspace?.kind ?? 'local'}
          disabled={disabled}
          onChange={(event) =>
            setDraftTask({
              ...draftTask,
              workspace:
                event.target.value === 'newWorktree' ? { kind: 'newWorktree' } : { kind: 'local' },
            })
          }
        >
          <option value="local">Local</option>
          <option value="newWorktree">New worktree</option>
          {draftTask.workspace?.kind === 'worktree' && (
            <option value="worktree">{draftTask.workspace.name}</option>
          )}
        </select>
      </label>
      {draftTask.workspace?.kind === 'newWorktree' && connectedClient && projectPath && (
        <WorktreeBasePicker
          key={draftTask.id}
          client={connectedClient}
          projectPath={projectPath}
          value={draftTask.workspace.baseBranch ?? null}
          disabled={disabled}
          onChange={(baseBranch) =>
            setDraftTask((current) =>
              current?.id === draftTask.id && current.workspace?.kind === 'newWorktree'
                ? { ...current, workspace: { kind: 'newWorktree', baseBranch } }
                : current,
            )
          }
        />
      )}
    </div>
  )
}

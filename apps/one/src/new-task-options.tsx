import type { AgentSession, ProviderKind } from '@waku/client'
import styles from './desktop-home.style'
export function NewTaskOptions({
  draftTask,
  setDraftTask,
  disabled,
}: {
  draftTask: AgentSession
  setDraftTask: (
    update: AgentSession | ((current: AgentSession | null) => AgentSession | null),
  ) => void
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
    </div>
  )
}

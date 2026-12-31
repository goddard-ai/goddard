import { useContext } from 'react'
import type { AgentSession, WakuClient } from '@waku/client'
import { employeeBranchLabel } from './branch-choice'
import { useCheckoutBranches } from './composer-branch'
import { DesktopLanguage, desktopText } from './desktop-language'
import { PickerIcon } from './picker-icon'
import styles from './composer-workspace.style'

export type EmployeeCheckout = { remote: boolean; path?: string; accent: boolean }
type Owner = { task: AgentSession; client: WakuClient }

function EmployeeBranch({ task, client, cwd }: Owner & { cwd: string }) {
  const locale = useContext(DesktopLanguage)
  const { snapshot } = useCheckoutBranches(client, task.id, cwd, task.status)
  const branch = employeeBranchLabel(task, snapshot, desktopText(locale, 'branches.detached_head'))
  if (!branch) return null
  return (
    <span className={styles.chip} data-readonly="true" data-branch="true">
      <PickerIcon icon="branch" />
      <span className={styles.label}>{branch}</span>
    </span>
  )
}

export function EmployeeWorkspace({
  client,
  task,
  checkout,
  project,
}: Owner & { checkout: EmployeeCheckout; project: string }) {
  const locale = useContext(DesktopLanguage)
  const workspace = task.workspace
  const local = !workspace || workspace.kind === 'local'
  const cwd = workspace?.kind === 'worktree' ? workspace.path : checkout.path
  const label =
    workspace?.kind === 'worktree'
      ? workspace.name
      : desktopText(locale, local ? 'workspace.local' : 'workspace.new_worktree')
  return (
    <>
      <span className={styles.chip} data-readonly="true" data-project="true">
        <PickerIcon icon={checkout.remote ? 'server' : 'folder'} />
        <span className={styles.label}>{project}</span>
      </span>
      <span className={styles.chip} data-readonly="true" data-accent={local && checkout.accent}>
        <PickerIcon icon={local ? 'local' : 'fork'} />
        <span className={styles.label}>{label}</span>
      </span>
      {cwd && <EmployeeBranch client={client} task={task} cwd={cwd} />}
    </>
  )
}

import { resolveShortcut } from './composer-shortcuts'

export type PickerKind = 'branch' | 'workspace'
const actions = ['open', 'cycle', 'up', 'down', 'release', 'confirm', 'cancel'] as const
export type PickerAction = (typeof actions)[number]
export type TerminalPicker = `${PickerKind}-${PickerAction}`

export function isTerminalPicker(action: unknown): action is TerminalPicker {
  return (
    typeof action === 'string' &&
    actions.some((step) => action === 'branch-' + step || action === 'workspace-' + step)
  )
}

export function terminalPicker(action: TerminalPicker) {
  const kind = action.startsWith('branch-') ? 'branch' : 'workspace'
  const step = action.slice(kind.length + 1) as PickerAction
  return { kind, step }
}

export function pickerShortcuts(
  bytes: ArrayBuffer | undefined,
  kind: PickerKind,
  context: '' | 'Terminal' = '',
) {
  const branch = kind === 'branch'
  return resolveShortcut(
    bytes,
    branch ? 'workspace.toggle_branch_picker' : 'workspace.toggle_workspace',
    context,
    '',
    branch ? ['secondary', 'alt', 'shift', 'n'] : ['secondary', 'alt', 'n'],
  )
}

// WebKit may send the release before the newly mounted picker has keyboard focus.
// Only the pane that opened the picker can finish that gesture.
export function pickerHandoff(
  active: () => object | null,
  dispatch: (step: PickerAction) => void,
  canOpen: () => boolean,
) {
  let owner: { pane: string; cursor: object } | undefined
  return (step: PickerAction, pane: string) => {
    const cursor = active()
    if (!cursor) {
      if ((step !== 'cycle' && step !== 'open') || !canOpen()) return
    } else if (owner?.pane !== pane || owner.cursor !== cursor) return
    owner = undefined
    dispatch(step)
    const next = active()
    if (next && (step === 'cycle' || step === 'up' || step === 'down')) {
      owner = { pane, cursor: next }
    }
  }
}

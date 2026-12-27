import type { AgentSession } from '@waku/client'
import { desktopText, type DesktopLocale } from './desktop-language'
import { resolveShortcut } from './composer-shortcuts'
import { shortcutLabel, shortcutSequence, optionLetter } from './shortcut-sequence'

type WorkspaceOption = { kind: 'local' | 'planned' | 'current'; label: string; selected: boolean }

export function workspaceOptions(
  locale: DesktopLocale,
  workspace: AgentSession['workspace'],
  git: boolean,
) {
  const rows: WorkspaceOption[] = [
    {
      kind: 'local',
      label: desktopText(locale, 'workspace.local'),
      selected: !workspace || workspace.kind === 'local',
    },
  ]
  if (git)
    rows.push({
      kind: 'planned',
      label: desktopText(locale, 'workspace.new_worktree'),
      selected: workspace?.kind === 'newWorktree',
    })
  if (workspace?.kind === 'worktree')
    rows.push({
      kind: 'current',
      selected: true,
      label: workspace.branch
        ? desktopText(locale, 'keyboard_options.current_worktree', { branch: workspace.branch })
        : desktopText(locale, 'keyboard_options.current_worktree_unknown'),
    })
  return rows
}

export type WorkspaceCursor = {
  rows: ReturnType<typeof workspaceOptions>
  index: number
  armed: boolean
}
export function stepWorkspace(cursor: WorkspaceCursor, direction: number) {
  const count = cursor.rows.length
  return { ...cursor, index: (cursor.index + direction + count) % count }
}
export function openWorkspaceOptions(rows: WorkspaceCursor['rows'], armed: boolean) {
  const cursor = {
    rows,
    index: Math.max(
      0,
      rows.findIndex((row) => row.selected),
    ),
    armed,
  }
  // The workspace chord starts one row past the current choice. Opening
  // from the palette has no held modifiers and leaves the selection alone.
  return armed ? stepWorkspace(cursor, 1) : cursor
}
export function workspaceHold(event: Pick<KeyboardEvent, 'metaKey' | 'altKey'>) {
  return event.metaKey && event.altKey
}
export function workspaceKeys(bytes?: ArrayBuffer, picker: 'workspace' | 'branch' = 'workspace') {
  const branch = picker === 'branch'
  const controls = resolveShortcut(
    bytes,
    branch ? 'workspace.toggle_branch_picker' : 'workspace.toggle_workspace',
    '',
    '',
    branch ? ['secondary', 'alt', 'shift', 'n'] : ['secondary', 'alt', 'n'],
  ).map((keys) => ({ keys, action: 'toggle' as const }))
  const sequence = shortcutSequence<'toggle'>()
  return {
    hint: controls.length ? shortcutLabel(controls[controls.length - 1]!.keys) : undefined,
    reset: sequence.reset,
    match(event: KeyboardEvent) {
      return sequence.match(optionLetter(event), event.isComposing, controls)
    },
  }
}

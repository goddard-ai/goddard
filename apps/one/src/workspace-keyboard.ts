import type { EnvironmentOption } from './execution-environment'
import type { AccessOption } from './access-mode'
import type { FavoriteOption } from './favorite-cycle'
import type { AgentSession, ProviderModel } from '@waku/client'
import { modelAndEffort } from './sidebar-model-detail'
import { requestText, desktopText, type DesktopLocale } from './desktop-language'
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

export type EffortOption = {
  kind: 'effort'
  value: string | null
  label: string
  description?: string
  selected: boolean
}

export function effortOptions(
  locale: DesktopLocale,
  task: Pick<AgentSession, 'provider' | 'model' | 'reasoning_effort'>,
  models: readonly ProviderModel[],
): EffortOption[] {
  const { model, effort } = modelAndEffort(task, models)
  if (!model?.reasoning_efforts.length) return []
  const reset = task.provider === 'openCode'
  const current =
    effort?.id ??
    (reset ? null : (model.default_reasoning_effort ?? model.reasoning_efforts[0]!.id))
  const rows: EffortOption[] = model.reasoning_efforts.map(({ id, label, label_i18n }) => ({
    kind: 'effort',
    value: id,
    label: requestText(locale, label_i18n ?? undefined, label),
    selected: current === id,
  }))
  if (reset)
    rows.unshift({
      kind: 'effort',
      value: null,
      label: desktopText(locale, 'keyboard_options.default_effort'),
      description: desktopText(locale, 'keyboard_options.default_effort_description'),
      selected: current === null,
    })
  return rows
}

export type ChoiceCursor = {
  rows: (WorkspaceOption | EffortOption | FavoriteOption | AccessOption | EnvironmentOption)[]
  index: number
  armed: boolean
}
export function stepChoice(cursor: ChoiceCursor, direction: number) {
  const count = cursor.rows.length
  const index =
    cursor.index < 0 ? (direction < 0 ? count - 1 : 0) : (cursor.index + direction + count) % count
  return { ...cursor, index }
}
export function stepAccess(cursor: ChoiceCursor) {
  const modes = cursor.rows.filter((row) => row.kind === 'access')
  const index = cursor.index >= modes.length ? -1 : cursor.index
  return { ...cursor, index: stepChoice({ ...cursor, rows: modes, index }, 1).index }
}
export function openChoices(rows: ChoiceCursor['rows'], armed: boolean, direction = 1) {
  const cursor = { rows, index: rows.findIndex((row) => row.selected), armed }
  return armed ? stepChoice(cursor, direction) : { ...cursor, index: Math.max(0, cursor.index) }
}

export function effortKeys(
  bytes?: ArrayBuffer,
  mode: 'favorites' | 'effort' | 'access' = 'effort',
  environmentEnabled = false,
) {
  if (mode === 'access') {
    const controls = resolveShortcut(bytes, 'workspace.toggle_runtime_mode_picker', '', '', [
      'secondary',
      '.',
    ]).map((keys) => ({ keys, action: 'forward' as const }))
    const environment = resolveShortcut(bytes, 'workspace.toggle_environment', '', '', [
      'secondary',
      'shift',
      '.',
    ]).map((keys) => ({ keys, action: 'environment' as const }))
    const sequence = shortcutSequence<'forward' | 'environment'>()
    return {
      shortcut: controls.at(-1)?.keys,
      hint: controls.length ? shortcutLabel(controls[controls.length - 1]!.keys) : undefined,
      reset: sequence.reset,
      match(event: KeyboardEvent) {
        return sequence.match(
          event.code === 'Period'
            ? {
                key: '.',
                metaKey: event.metaKey,
                ctrlKey: event.ctrlKey,
                altKey: event.altKey,
                shiftKey: event.shiftKey,
                repeat: event.repeat,
              }
            : event,
          event.isComposing,
          environmentEnabled ? [...controls, ...environment] : controls,
        )
      },
    }
  }
  const context = 'ComposerExists && !Terminal'
  const controls = (['forward', 'backward'] as const).flatMap((action) => {
    const backward = action === 'backward'
    const favorite = mode === 'favorites'
    const actionName = favorite ? 'model.cycle_favorite' : 'model.cycle_effort'
    return resolveShortcut(
      bytes,
      backward ? actionName + '_backward' : actionName,
      context,
      context,
      favorite
        ? backward
          ? ['alt', 'shift', 'tab']
          : ['alt', 'tab']
        : backward
          ? ['secondary', 'shift', 'e']
          : ['secondary', 'e'],
    ).map((keys) => ({ keys, action }))
  })
  const sequence = shortcutSequence<'forward' | 'backward'>()
  const forward = controls.filter((item) => item.action === 'forward').at(-1)
  return {
    hint: forward ? shortcutLabel(forward.keys) : undefined,
    shortcut: forward?.keys,
    reset: sequence.reset,
    match(event: KeyboardEvent) {
      return sequence.match(optionLetter(event), event.isComposing, controls)
    },
  }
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
    shortcut: controls.at(-1)?.keys,
    reset: sequence.reset,
    match(event: KeyboardEvent) {
      return sequence.match(optionLetter(event), event.isComposing, controls)
    },
  }
}

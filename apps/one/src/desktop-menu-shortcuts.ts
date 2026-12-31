import type { NSMenu, NSMenuDelegate, NSEvent_ModifierFlags } from 'one/macos/AppKit'
import type desktop from '../app/_desktop'
import { composerShortcuts, type Stroke } from './composer-shortcuts'
import { terminalShortcuts, type TerminalShortcut } from './terminal-shortcuts'
import { modelPickerKeys } from './model-picker'
import { effortKeys, workspaceKeys } from './workspace-keyboard'
import { fileShortcuts, usageShortcuts } from './file-shortcuts'
import { shortcutLabel } from './shortcut-sequence'

type Command = keyof typeof desktop.commands

function modifiers(key: Stroke) {
  const mask: NSEvent_ModifierFlags = []
  if (key.control) mask.push('control')
  if (key.alt) mask.push('option')
  if (key.shift) mask.push('shift')
  if (key.platform) mask.push('command')
  if (key.function) mask.push('function')
  return mask
}

export function desktopMenuShortcuts(bytes?: ArrayBuffer): NSMenuDelegate {
  const bindings = terminalShortcuts(bytes)
  const last = (action: TerminalShortcut) => bindings.findLast((row) => row.action === action)?.keys
  const { profile } = fileShortcuts(bytes)
  const hints: Partial<Record<Command, Stroke[] | undefined>> = {
    openSettings: last('settings'),
    newTask: profile.newTask.at(-1),
    newTaskIn: profile.newTaskIn.at(-1),
    newProject: profile.newProject.at(-1),
    runProjectScript: last('run-script'),
    palette: last('palette'),
    sidebar: last('sidebar'),
    rightPanel: last('right'),
    gitPanel: last('git'),
    focusComposer: composerShortcuts(bytes).at(-1),
    focusTerminal: last('focus'),
    modelPicker: modelPickerKeys(bytes).shortcut,
    branchPicker: workspaceKeys(bytes, 'branch').shortcut,
    modePicker: effortKeys(bytes, 'access').shortcut,
    workspacePicker: workspaceKeys(bytes).shortcut,
    usagePanel: usageShortcuts(bytes).shortcut,
    fpsCounter: last('fps'),
    closeSurface: last('close'),
  }
  // AppKit consumes registered equivalents before One receives keydown.
  // Install them only during menu tracking, so held-key cycling, terminal
  // focus and multi-stroke commands stay with the workspace dispatcher.
  function update(menu: NSMenu, open: boolean) {
    for (const item of menu.items) {
      const id = item.representedObject
      if (typeof id !== 'string' || !Object.hasOwn(hints, id)) continue
      const keys = hints[id as Command]
      const key = keys?.[0]
      if (!key) continue
      if (keys.length === 1 && key.key.length === 1) {
        item.keyEquivalentModifierMask = open ? modifiers(key) : []
        item.keyEquivalent = open ? key.key : ''
      } else {
        // A compound sequence can't be registered as an AppKit equivalent.
        const suffix = '    ' + shortcutLabel(keys)
        if (open && !item.title.endsWith(suffix)) item.title += suffix
        if (!open && item.title.endsWith(suffix)) item.title = item.title.slice(0, -suffix.length)
      }
    }
  }
  return {
    menuWillOpen: (menu) => update(menu, true),
    menuDidClose: (menu) => update(menu, false),
  }
}

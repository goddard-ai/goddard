import { fileShortcuts, usageShortcuts } from './file-shortcuts'
import { shortcutLabel } from './shortcut-sequence'
import { createContext, useEffect, useState } from 'react'
import { nextUnreadShortcut, taskNavigationProfile } from './task-navigation-shortcuts'
import {
  terminalShortcuts,
  workspaceGitBindings,
  workspaceShortcutHint,
  type WorkspaceShortcut,
  type ServerShortcut,
} from './terminal-shortcuts'
import { FileHandle, FileManager, NSURL } from 'one/macos/Foundation'
import {
  annotationShortcuts,
  type AnnotationContext,
  composerShortcuts,
  keybindingsLimit,
} from './composer-shortcuts'

export const AvailableShortcuts = createContext({
  automations: false, inbox: false, projects: false, issue: false, restored: false, server: false,
})

let cached:
  | {
      saved?: ArrayBuffer
      navigation: ReturnType<typeof taskNavigationProfile>
      terminal: ReturnType<typeof terminalShortcuts>
      git: ReturnType<typeof workspaceGitBindings>
      desktop: ReturnType<typeof composerShortcuts>
      preview: ReturnType<typeof composerShortcuts>
      Transcript: ReturnType<typeof annotationShortcuts>
      FileEditorPane: ReturnType<typeof annotationShortcuts>
    }
  | undefined

// Read the local desktop profile once, even when the selected task is remote.
function profile() {
  if (!cached) {
    let saved: ArrayBuffer | undefined
    try {
      const home = NSURL.initString(FileManager.default.homeDirectoryForCurrentUser)?.path
      const file = home && FileHandle.initForReadingAtPath(home + '/.goddard/keybindings.json')
      if (file) {
        try {
          saved = file.readData(keybindingsLimit + 1)
        } finally {
          file.close()
        }
      }
    } catch {
      // An absent or unreadable profile uses the catalog default.
    }
    cached = {
      saved,
      navigation: taskNavigationProfile(saved),
      terminal: terminalShortcuts(saved),
      git: workspaceGitBindings(saved),
      desktop: composerShortcuts(saved),
      Transcript: annotationShortcuts(saved, 'Transcript'),
      FileEditorPane: annotationShortcuts(saved, 'FileEditorPane'),
      preview: composerShortcuts(saved, 'WireframePreview'),
    }
  }
  return cached
}

export function desktopComposerShortcuts(context?: 'WireframePreview') {
  return context ? profile().preview : profile().desktop
}

export function desktopAnnotationShortcuts(context: AnnotationContext) {
  return profile()[context]
}

export function desktopShortcutProfile() {
  return profile().saved
}

export function desktopTerminalShortcuts() {
  return profile().terminal
}

export function useWorkspaceShortcutHint(action: WorkspaceShortcut | ServerShortcut) {
  const [hint, setHint] = useState<string>()
  useEffect(() => setHint(workspaceShortcutHint(desktopTerminalShortcuts(), action)), [action])
  return hint
}

export function desktopGitBindings() {
  return profile().git
}

export function desktopTaskNavigation() {
  return profile().navigation
}

export function useFileShortcutHints() {
  const [hints, setHints] = useState<
    Partial<Record<'newTask' | 'newTaskIn' | 'newProject' | 'usage' | 'nextUnread', string>>
  >({})
  useEffect(() => {
    const bytes = desktopShortcutProfile()
    const { profile } = fileShortcuts(bytes)
    const usage = usageShortcuts(bytes).shortcut
    const label = (action: keyof typeof profile) => {
      const keys = profile[action].at(-1)
      return keys && shortcutLabel(keys)
    }
    setHints({
      newTask: label('newTask'),
      newTaskIn: label('newTaskIn'),
      newProject: label('newProject'),
      usage: usage && shortcutLabel(usage),
      nextUnread: nextUnreadShortcut(desktopTaskNavigation()),
    })
  }, [])
  return hints
}

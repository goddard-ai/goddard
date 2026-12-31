import { insideWorkspace } from './archive-cleanup'
import type { WakuClient } from '@waku/client'
import type { GitFileTarget } from './git-file-content'
import { createGitFileEditor } from './git-file-editor-store'

type Editor = ReturnType<typeof createGitFileEditor>

// Two tasks can share the checkout on disk, but never a draft or save receipt.
export type FileEditorScope = {
  daemon: string
  cwd: string
  taskId: string
  privateTask: boolean
}

export function editorKey(
  { daemon, cwd, taskId, privateTask }: FileEditorScope,
  target: GitFileTarget,
) {
  return JSON.stringify([
    daemon,
    cwd,
    taskId,
    privateTask,
    target.path,
    target.source,
    target.root ?? null,
    target.ref ?? null,
    !!target.linked,
  ])
}

// A tab can outlive its preview. Watching the marker must not retain a clean editor
// or subscribe the entire strip to every keystroke.
export function createFileEditors() {
  const editors = new Map<string, Editor>()
  const files = new WeakMap<Editor, { scope: FileEditorScope; target: GitFileTarget }>()
  const markers = new Map<string, Set<() => void>>()

  function release(key: string, editor: Editor) {
    if (editor.hasSubscribers() || editor.hasPendingChanges() || editors.get(key) !== editor) return
    editor.dispose()
    editors.delete(key)
  }

  function acquire(client: WakuClient, scope: FileEditorScope, target: GitFileTarget): Editor {
    const key = editorKey(scope, target)
    const current = editors.get(key)
    if (current) return current
    if (editors.size >= 32) {
      for (const [oldKey, old] of editors) {
        release(oldKey, old)
        if (editors.size < 32) break
      }
    }
    const editor = createGitFileEditor(client, scope.cwd, target, (pending) => {
      if (editors.get(key) !== editor) return
      for (const notify of markers.get(key) ?? []) notify()
      if (!pending && !editor.hasSubscribers()) queueMicrotask(() => release(key, editor))
    })
    files.set(editor, { scope, target })
    editors.set(key, editor)
    return editor
  }

  function watch(key: string, notify: () => void) {
    let listeners = markers.get(key)
    if (!listeners) markers.set(key, (listeners = new Set()))
    listeners.add(notify)
    return () => {
      listeners.delete(notify)
      if (!listeners.size) markers.delete(key)
    }
  }

  function terminalChanges(ids: readonly string[]) {
    const owners = new Set(ids.map((id) => 'terminal:' + id))
    const pending = []
    for (const [key, editor] of editors) {
      if (!editor.hasPendingChanges()) continue
      const file = files.get(editor)!
      if (owners.has(file.scope.taskId)) pending.push({ key, ...file, state: editor.getSnapshot() })
    }
    return pending
  }

  // Recheck the entire group before releasing any buffer. A confirmation
  // never covers edits or save transitions that happened under the dialog.
  function releaseTerminalFiles(
    ids: readonly string[],
    approved: ReturnType<typeof terminalChanges>,
  ) {
    const current = terminalChanges(ids)
    if (
      current.length !== approved.length ||
      current.some(
        ({ key, state }, index) =>
          state.saving || key !== approved[index]?.key || state !== approved[index]?.state,
      )
    )
      return false
    for (const { key } of current) {
      editors.get(key)!.dispose()
      editors.delete(key)
      for (const notify of markers.get(key) ?? []) notify()
    }
    return true
  }

  return {
    terminalChanges,
    releaseTerminalFiles,
    acquire,
    release,
    watch,
    inUse(path: string) {
      for (const editor of editors.values()) {
        const { scope, target } = files.get(editor)!
        if (
          (insideWorkspace(scope.cwd, path) ||
            (target.root && insideWorkspace(target.root, path))) &&
          (editor.hasSubscribers() || editor.hasPendingChanges())
        )
          return true
      }
      return false
    },
    pending: (key: string) => editors.get(key)?.hasPendingChanges() ?? false,
  }
}

export const fileEditors = createFileEditors()

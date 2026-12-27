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
  const roots = new WeakMap<Editor, string[]>()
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
    roots.set(editor, target.root ? [scope.cwd, target.root] : [scope.cwd])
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

  return {
    acquire,
    release,
    watch,
    inUse(path: string) {
      for (const editor of editors.values()) {
        if (
          roots.get(editor)?.some((root) => insideWorkspace(root, path)) &&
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

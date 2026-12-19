import type { WakuClient } from '@waku/client'
import { TextArea } from 'one/ui'
import { useEffect, useMemo, useRef, useSyncExternalStore } from 'react'
import { createGitFileEditor } from './git-file-editor-store'
import type { GitFileTarget } from './git-file-content'
import { filePositionOffset } from './file-position'
import styles from './git-file-preview.style'

const editors = new Map<string, ReturnType<typeof createGitFileEditor>>()

export function GitFilePreview({
  client,
  cwd,
  daemon,
  target,
  onClose,
}: {
  client: WakuClient
  cwd: string
  daemon: string
  target: GitFileTarget
  onClose: () => void
}) {
  const key = JSON.stringify([daemon, cwd, target.path, target.source, target.root ?? null])
  const editor = useMemo(() => {
    let existing = editors.get(key)
    if (!existing) {
      if (editors.size >= 32) {
        for (const [oldKey, old] of editors) {
          const value = old.getSnapshot()
          if (
            !old.hasSubscribers() &&
            !value.saving &&
            !value.uncertain &&
            (value.base === null || value.text === value.base)
          )
            editors.delete(oldKey)
          if (editors.size < 32) break
        }
      }
      existing = createGitFileEditor(client, cwd, target)
      editors.set(key, existing)
    }
    return existing
  }, [key])
  const state = useSyncExternalStore(editor.subscribe, editor.getSnapshot, editor.getSnapshot)
  const input = useRef<HTMLTextAreaElement | null>(null)
  const appliedPosition = useRef<string | null>(null)
  useEffect(() => {
    editor.setClient(client)
    editor.start()
    return () => {
      queueMicrotask(() => {
        const value = editor.getSnapshot()
        if (
          !editor.hasSubscribers() &&
          !value.saving &&
          !value.uncertain &&
          (value.base === null || value.text === value.base) &&
          editors.get(key) === editor
        )
          editors.delete(key)
      })
    }
  }, [client, editor, key])
  useEffect(() => {
    const position = target.position
    const field = input.current
    if (!position || position.id === appliedPosition.current || state.base === null || !field)
      return
    const offset = filePositionOffset(state.text, position.line, position.column)
    field.focus()
    field.setSelectionRange(offset, offset)
    appliedPosition.current = position.id
  }, [target.position?.id, state.base, editor])
  const dirty = state.base !== null && state.text !== state.base
  return (
    <section className={styles.panel} aria-label="File preview">
      <header className={styles.header}>
        <strong className={styles.title}>
          {target.path}
          {target.source === 'head' ? ' (HEAD)' : ''}
        </strong>
        {target.source === 'worktree' && dirty && <span>Unsaved</span>}
        <button type="button" onClick={onClose}>
          Close
        </button>
      </header>
      {target.source === 'head' && <span>Read-only</span>}
      {state.error && <p role="alert">{state.error}</p>}
      {state.uncertain && (
        <div role="alert">
          The save outcome is unknown. Check the file before saving again.{' '}
          <button type="button" disabled={state.saving} onClick={() => void editor.reconcile()}>
            Check file
          </button>
          {state.observed !== null && (
            <p>
              {state.observed === state.submitted
                ? 'The file currently matches the submitted text.'
                : 'The file currently matches its previous contents.'}{' '}
              <button type="button" disabled={state.saving} onClick={editor.acknowledge}>
                I checked the file
              </button>
            </p>
          )}
        </div>
      )}
      {state.loading ? (
        <p role="status">Loading file…</p>
      ) : state.base === null ? (
        <button type="button" onClick={() => editor.retryLoad()}>
          Retry
        </button>
      ) : target.source === 'head' ? (
        <pre className={styles.content}>{state.text}</pre>
      ) : (
        <>
          <TextArea
            ref={input}
            autoFocus
            aria-label={`Edit ${target.path}`}
            className={styles.input}
            value={state.text}
            onValueChange={editor.edit}
            onKeyDown={(event) => {
              if (
                event.key.toLowerCase() === 's' &&
                event.metaKey &&
                !event.altKey &&
                !event.ctrlKey
              ) {
                event.preventDefault()
                event.stopPropagation()
                void editor.save()
              }
            }}
          />
          <button
            type="button"
            disabled={!dirty || state.saving || state.uncertain}
            onClick={() => void editor.save()}
          >
            {state.saving ? 'Saving…' : 'Save'}
          </button>
        </>
      )}
    </section>
  )
}

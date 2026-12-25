import { registerSavePreview } from './palette-save'
import type { WakuClient } from '@waku/client'
import { TextArea } from 'one/ui'
import { useEffect, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore } from 'react'
import { createGitFileEditor } from './git-file-editor-store'
import type { GitFileTarget } from './git-file-content'
import { filePositionOffset, markdownHeadingLine } from './file-position'
import { FileFind } from './file-find'
import { fileFindMemory } from './file-find-memory'
import { WorkspaceTree } from './workspace-tree'
import { fileTreeParents } from './workspace-tree-data'
import { workspaceTreeState } from './workspace-tree-state'
import { useWorkspaceTreePersistence } from './workspace-tree-persistence'
import { AnnotationOffer } from './annotation-offer'
import {
  annotationWorkspacePath,
  selectedFilePassage,
  type AnnotationPassage,
} from './transcript-annotation'
import styles from './git-file-preview.style'

const editors = new Map<string, ReturnType<typeof createGitFileEditor>>()

export function GitFilePreview({
  client,
  cwd,
  daemon,
  taskId,
  treeScope,
  treeOwner,
  privateTask = true,
  workspaceRevision,
  target,
  onOpen,
  onClose,
  onAnnotate,
}: {
  client: WakuClient
  cwd: string
  daemon: string
  taskId: string
  treeScope?: string | null
  treeOwner?: string
  privateTask?: boolean
  workspaceRevision: number
  target: GitFileTarget
  onOpen: (target: GitFileTarget) => void
  onClose: () => void
  onAnnotate?: (passage: AnnotationPassage, comment: string) => void
}) {
  const key = JSON.stringify([
    daemon,
    cwd,
    target.path,
    target.source,
    target.root ?? null,
    target.ref ?? null,
    !!target.linked,
  ])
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
          ) {
            old.dispose()
            editors.delete(oldKey)
          }
          if (editors.size < 32) break
        }
      }
      existing = createGitFileEditor(client, cwd, target)
      editors.set(key, existing)
    }
    return existing
  }, [key])
  const state = useSyncExternalStore(editor.subscribe, editor.getSnapshot, editor.getSnapshot)
  const owner = treeOwner ?? treeScope ?? daemon
  const tree = useMemo(() => workspaceTreeState(owner, taskId, cwd), [owner, taskId, cwd])
  useWorkspaceTreePersistence(tree, treeScope ?? null, taskId, cwd, privateTask)
  const { visible: treeOpen } = useSyncExternalStore(
    tree.subscribe,
    tree.getSnapshot,
    tree.getSnapshot,
  )
  const scope = JSON.stringify([daemon, cwd])
  const lastRepository = useRef<{ scope: string; root: string | null }>({ scope, root: null })
  if (lastRepository.current.scope !== scope) lastRepository.current = { scope, root: null }
  if (target.root) lastRepository.current.root = null
  else if (state.root) lastRepository.current.root = state.root
  const repository = target.root ? null : (state.root ?? lastRepository.current.root)
  useEffect(() => {
    if (!repository && !target.root) return
    tree.reveal(
      JSON.stringify([target.path, target.root ?? null, repository]),
      fileTreeParents(cwd, repository, target),
    )
  }, [tree, cwd, repository, target.path, target.root])
  const input = useRef<HTMLTextAreaElement | null>(null)
  const body = useRef<HTMLDivElement | null>(null)
  const [findOpen, setFindOpen] = useState(false)
  const [findSeed, setFindSeed] = useState('')
  const [findFocus, setFindFocus] = useState(0)
  const [replaceRequest, setReplaceRequest] = useState(0)
  const findOwnerKey = JSON.stringify([daemon, cwd, taskId, !!privateTask])
  const previousFindOwner = useRef(findOwnerKey)
  const findMemory = useMemo(() => fileFindMemory(findOwnerKey), [findOwnerKey])
  useLayoutEffect(() => {
    if (previousFindOwner.current !== findOwnerKey) {
      previousFindOwner.current = findOwnerKey
      setFindOpen(false)
    }
  }, [findOwnerKey])
  const [annotationError, setAnnotationError] = useState<string | null>(null)
  const [panelWidth, setPanelWidth] = useState(0)
  useEffect(() => {
    const element = body.current
    if (!element) return
    const measure = () => setPanelWidth(element.getBoundingClientRect().width)
    measure()
    const observer = new ResizeObserver(measure)
    observer.observe(element)
    return () => observer.disconnect()
  }, [])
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
        ) {
          editor.dispose()
          editors.delete(key)
        }
      })
    }
  }, [client, editor, key])
  useEffect(() => {
    const position = target.position
    const field = input.current
    if (!position || position.id === appliedPosition.current || state.base === null || !field)
      return
    const line = 'heading' in position ? markdownHeadingLine(state.text, position.heading) : position.line
    appliedPosition.current = position.id
    if (line === undefined) return
    const offset = filePositionOffset(state.text, line, 'column' in position ? position.column : 1)
    field.focus()
    field.setSelectionRange(offset, offset)
  }, [target.position?.id, state.base, editor])
  useEffect(
    () =>
      registerSavePreview(() => {
        if (target.source === 'worktree') void editor.save()
      }),
    [editor, target.source],
  )
  const dirty = state.base !== null && state.text !== state.base
  const annotationPath = state.root ? annotationWorkspacePath(cwd, state.root, target.path) : null
  return (
    <section
      className={styles.panel}
      aria-label="File preview"
      onKeyDown={(event) => {
        if (
          !event.metaKey ||
          event.ctrlKey ||
          event.shiftKey ||
          event.nativeEvent.isComposing ||
          event.repeat ||
          event.key.toLowerCase() !== 'f'
        ) return
        if (event.target !== input.current) return
        event.preventDefault()
        event.stopPropagation()
        const selected = input.current
          ? input.current.value.slice(input.current.selectionStart ?? 0, input.current.selectionEnd ?? 0)
          : ''
        setFindSeed(selected && !selected.includes('\n') ? selected : '')
        setFindOpen(true)
        setFindFocus((value) => value + 1)
        if (event.altKey && target.source === 'worktree')
          setReplaceRequest((value) => value + 1)
      }}
    >
      <div ref={body} className={styles.body}>
        <div className={styles.editor}>
          <header className={styles.header}>
            <strong className={styles.title}>
              {target.path}
              {target.source === 'head'
                ? ' (HEAD)'
                : target.source === 'base' && state.origin === 'linked'
                  ? ' (project untracked file)'
                  : target.source === 'base'
                    ? ` (${target.ref})`
                    : ''}
            </strong>
            {target.source === 'worktree' && dirty && <span>Unsaved</span>}
            {target.source !== 'base' && (
              <button
                type="button"
                className={styles.treeToggle}
                aria-label={treeOpen ? 'Hide file tree' : 'Show file tree'}
                aria-pressed={treeOpen}
                onClick={() => tree.setVisible(!treeOpen)}
              >
                <svg
                  width="12"
                  height="12"
                  viewBox="0 0 24 24"
                  fill="none"
                  stroke="currentColor"
                  strokeWidth="2"
                  strokeLinecap="round"
                  strokeLinejoin="round"
                  aria-hidden="true"
                >
                  <rect width="18" height="18" x="3" y="3" rx="3" />
                  <path d="M15 3v18" />
                </svg>
              </button>
            )}
            <button type="button" onClick={onClose}>
              Close
            </button>
          </header>
          {findOpen && previousFindOwner.current === findOwnerKey && (
            <FileFind
              text={state.text}
              targetKey={JSON.stringify([findOwnerKey, key])}
              ready={state.base !== null}
              editable={target.source === 'worktree' && state.base !== null}
              field={input}
              seed={findSeed}
              memory={findMemory}
              focusRequest={findFocus}
              replaceRequest={replaceRequest}
              edit={editor.edit}
              getSnapshot={editor.getSnapshot}
              close={() => {
                setFindOpen(false)
                input.current?.focus()
              }}
            />
          )}
          {target.source !== 'worktree' && <span>Read-only</span>}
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
          {onAnnotate && target.source === 'worktree' && annotationPath && state.base !== null && (
            <AnnotationOffer
              key={JSON.stringify([daemon, cwd, taskId, target.path, privateTask])}
              owner={body}
              read={(event) => {
                const field = input.current
                if (
                  !field ||
                  document.activeElement !== field ||
                  (event.type === 'pointerup' &&
                    event.target !== field &&
                    !field.contains(event.target as Node))
                )
                  return null
                const text = editor.getSnapshot().text
                if (
                  field.value !== text ||
                  field.selectionStart == null ||
                  field.selectionEnd == null
                )
                  return null
                return selectedFilePassage(
                  annotationPath,
                  text,
                  field.selectionStart,
                  field.selectionEnd,
                )
              }}
              clear={() => {
                const field = input.current
                if (field) field.setSelectionRange(field.selectionEnd, field.selectionEnd)
              }}
              focus={() => input.current?.focus()}
              commit={(passage, comment) => {
                try {
                  onAnnotate(passage, comment)
                  setAnnotationError(null)
                } catch (cause) {
                  setAnnotationError(
                    cause instanceof Error ? cause.message : 'Could not add annotation.',
                  )
                }
              }}
            />
          )}
          {annotationError && <p role="alert">{annotationError}</p>}
          {state.loading ? (
            <p role="status">Loading file…</p>
          ) : state.base === null ? (
            <button type="button" onClick={() => editor.retryLoad()}>
              Retry
            </button>
          ) : target.source !== 'worktree' ? (
            <TextArea
              ref={input}
              readOnly
              aria-label={`Read ${target.path}`}
              className={styles.readOnly}
              value={state.text}
            />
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
        </div>
        {target.source !== 'base' && treeOpen && (
          <WorkspaceTree
            key={JSON.stringify([daemon, cwd])}
            client={client}
            root={cwd}
            repository={repository}
            target={target}
            tree={tree}
            workspaceRevision={workspaceRevision}
            panelWidth={panelWidth}
            local={daemon === 'local'}
            onOpen={onOpen}
          />
        )}
      </div>
    </section>
  )
}

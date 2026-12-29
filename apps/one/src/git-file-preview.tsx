import { DesktopSidePanelLayout } from './desktop-side-panel'
import { CheckoutLinks, ReviewFileLink } from './git-review-links'
import { GitHubLink } from './github-link'
import { watchGithubFile } from './git-file-link'
import { FileTypeIcon } from './file-type-icon-view'
import { fileImageType } from './file-image'
import { FileImagePreview, useFileImage } from './file-image-preview'
import { subscribeWorkspaceInvalidation } from './workspace-invalidation'
import { DesktopLanguage, desktopText } from './desktop-language'
import { FileWireframes, FileWireframeView } from './file-wireframe-view'
import { wireframePath } from './wireframe-requests'
import { registerLineJump } from './palette-file'
import { registerSavePreview } from './palette-save'
import type { WakuClient } from '@waku/client'
import { Input, TextArea } from 'one/ui'
import { Markdown } from 'one/markdown'
import { One } from 'one'
import { createButton } from 'onyxia/pandacss'
import { useCallback, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore } from 'react'
import { editorKey, fileEditors } from './git-file-editors'
import type { GitFileTarget } from './git-file-content'
import {
  captureEditorView, editorLineAt, editorViews, pendingEditorScroll, restoreEditorView,
  revealEditorRange, type EditorView,
} from './file-editor-view'
import { filePositionOffset, goToFileLine, markdownHeadingLine } from './file-position'
import { markdownPreviewWorkspaceFile } from './file-finder-links'
import { initialMarkdownPreviewPreference } from './markdown-preview-preference.macos'
import { FileFind, type FileFindHandle } from './file-find'
import { fileFindShortcuts } from './file-find-shortcut'
import { desktopShortcutProfile } from './desktop-shortcuts.macos'
import { FileFindIcon } from './file-find-icons'
import { fileFindMemory } from './file-find-memory'
import { WorkspaceTree } from './workspace-tree'
import { fileTreeParents } from './workspace-tree-data'
import { workspaceTreeState } from './workspace-tree-state'
import { useWorkspaceTreePersistence } from './workspace-tree-persistence'
import { existingFilePassage, pressedFilePassage, saveFilePassage, type FileAnnotations } from './plan-annotation-edit'
import { markdownPassage, markdownSelection } from './plan-annotation'
import { AnnotationOffer, annotationSelection } from './annotation-offer'
import {
  annotationWorkspacePath,
  selectedFilePassage,
  type AnnotationPassage,
} from './transcript-annotation'
import styles from './git-file-preview.style'
import findStyles from './file-find.style'

const LineJumpButton = createButton(findStyles.button)

export function GitFilePreview({
  projectName,
  client,
  cwd,
  daemon,
  taskId,
  treeScope,
  treeOwner,
  privateTask = true,
  workspaceRevision: panelRevision,
  target,
  onOpen,
  onClose,
  fileAnnotations,
}: {
  projectName?: string
  client: WakuClient
  cwd: string
  daemon: string
  taskId: string
  treeScope?: string | null
  treeOwner?: string
  privateTask?: boolean
  workspaceRevision?: number
  target: GitFileTarget
  onOpen: (target: GitFileTarget) => void
  onClose: () => void
  fileAnnotations?: FileAnnotations
}) {
  const locale = useContext(DesktopLanguage)
  const editorScope = { daemon, cwd, taskId, privateTask }
  const key = editorKey(editorScope, target)
  const editor = useMemo(() => fileEditors.acquire(client, editorScope, target), [key])
  const state = useSyncExternalStore(editor.subscribe, editor.getSnapshot, editor.getSnapshot)
  const [markdownPreference, setMarkdownPreference] = useState({
    key: null as string | null, enabled: false,
  })
  const [previewPosition, setPreviewPosition] = useState<string | undefined>()
  const wireframes = useContext(FileWireframes)
  const wireframeFile = wireframes?.client === client && wireframes.session === taskId &&
    wireframes.cwd === cwd && (state.root ?? target.root) === cwd &&
    target.source === 'worktree' && wireframePath(target.path) ? wireframes : null
  const [sourceKey, setSourceKey] = useState<string | null>(null)
  // Standalone previews have no Git panel to forward workspace changes.
  const [standaloneRevision, setStandaloneRevision] = useState(0)
  const standalone = panelRevision === undefined
  useEffect(() => {
    if (standalone)
      return subscribeWorkspaceInvalidation(client, taskId, () => setStandaloneRevision(n => n + 1), cwd)
  }, [standalone, client, taskId, cwd])
  const workspaceRevision = panelRevision ?? standaloneRevision
  const fileScope = useMemo(() => ({ client, cwd, key, workspaceRevision }),
    [client, cwd, key, workspaceRevision])
  const [github, setGithub] = useState<{ scope: typeof fileScope; url: string } | null>(null)
  useEffect(() => watchGithubFile(client, cwd, target, url => {
    setGithub(url ? { scope: fileScope, url } : null)
  }), [fileScope])
  const imageType = fileImageType(target)
  const svg = imageType === 'svg+xml'
  const showImage = !!imageType && (!svg || (sourceKey !== key &&
    (!target.position || target.position.id === previewPosition)))
  const image = useFileImage(client, cwd, target, key, showImage, workspaceRevision, state.base)
  const linkRoot = showImage ? image?.root : state.root
  const showWireframe = !!wireframeFile && sourceKey !== key && (!target.position || target.position.id === previewPosition)
  const markdownFile = /\.(?:md|markdown|mdx|mdown)$/i.test(target.path)
  useEffect(() => {
    if (markdownFile) setMarkdownPreference(initialMarkdownPreviewPreference())
  }, [markdownFile])
  const [previewError, setPreviewError] = useState<string | null>(null)
  const showMarkdown = markdownFile && markdownPreference.enabled &&
    (!target.position || target.position.id === previewPosition)
  const previewing = showMarkdown || showWireframe || showImage
  const owner = treeOwner ?? treeScope ?? daemon
  const tree = useMemo(() => workspaceTreeState(owner, taskId, cwd), [owner, taskId, cwd])
  useWorkspaceTreePersistence(tree, treeScope ?? null, taskId, cwd, privateTask)
  const openEditor = useContext(DesktopSidePanelLayout)?.openEditor
  useEffect(() => {
    openEditor?.(tree, !!treeScope || privateTask)
  }, [openEditor, tree, treeScope, privateTask])
  const { visible: treeOpen } = useSyncExternalStore(
    tree.subscribe,
    tree.getSnapshot,
    tree.getSnapshot,
  )
  const scope = JSON.stringify([daemon, cwd])
  const lastRepository = useRef<{ scope: string; root: string | null }>({ scope, root: null })
  if (lastRepository.current.scope !== scope) lastRepository.current = { scope, root: null }
  if (target.root) lastRepository.current.root = null
  else if (image?.root || state.root) lastRepository.current.root = image?.root ?? state.root
  const repository = target.root ? null : (image?.root ?? state.root ?? lastRepository.current.root)
  useEffect(() => {
    if (!repository && !target.root) return
    tree.reveal(
      JSON.stringify([target.path, target.root ?? null, repository]),
      fileTreeParents(cwd, repository, target),
    )
  }, [tree, cwd, repository, target.path, target.root])
  const input = useRef<HTMLTextAreaElement | null>(null)
  const body = useRef<HTMLDivElement | null>(null)
  const preview = useRef<HTMLDivElement | null>(null)
  const lineInput = useRef<HTMLInputElement>(null)
  const lineJumpKey = JSON.stringify([key, taskId, privateTask])
  const [lineJump, setLineJump] = useState<{
    key: string
    query: string
    invalid: boolean
    origin: EditorView
  } | null>(null)
  const activeJump = lineJump?.key === lineJumpKey ? lineJump : null
  const lineJumpOpen = activeJump !== null
  const lineCount = useMemo(() => lineJumpOpen ? editorLineAt(state.text, state.text.length) : 0, [lineJumpOpen, state.text])
  useLayoutEffect(() => {
    setLineJump(null)
  }, [lineJumpKey])
  useLayoutEffect(() => {
    if (!activeJump) return
    lineInput.current?.focus()
    lineInput.current?.select()
  }, [activeJump?.key])
  function previewLine(query: string) {
    const field = input.current
    if (!field || !activeJump) return
    const position = goToFileLine(query, field.value)
    setLineJump({ ...activeJump, query, invalid: !!query.trim() && !position })
    if (!position) return
    revealEditorRange(field, position.start, position.end)
  }
  function closeLineJump(restore: boolean) {
    const field = input.current
    setLineJump(null)
    if (!field || !activeJump) return
    field.focus()
    if (restore) restoreEditorView(field, activeJump.origin)
  }
  const [findOpen, setFindOpen] = useState(false)
  const [findSeed, setFindSeed] = useState('')
  const [findFocus, setFindFocus] = useState(0)
  const [replaceRequest, setReplaceRequest] = useState(0)
  const findOwnerKey = JSON.stringify([daemon, cwd, taskId, !!privateTask])
  const findHandle = useRef<FileFindHandle | null>(null)
  const findKeys = useRef<ReturnType<typeof fileFindShortcuts> | null>(null)
  useEffect(() => {
    const keys = fileFindShortcuts(desktopShortcutProfile())
    findKeys.current = keys
    window.addEventListener('blur', keys.reset)
    return () => {
      window.removeEventListener('blur', keys.reset)
      findKeys.current = null
    }
  }, [findOwnerKey, key])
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
  const sourceMounted = !previewing && !state.loading && state.base !== null
  // Capture the native field before React removes it. Reading its scroll
  // offset later, after layout teardown, can return zero.
  const scrollFrame = useRef<number | null>(null)
  const attachInput = useCallback((field: HTMLTextAreaElement | null) => {
    if (scrollFrame.current !== null) cancelAnimationFrame(scrollFrame.current)
    scrollFrame.current = null
    if (!field && input.current)
      editorViews.save(key, captureEditorView(input.current), appliedPosition.current)
    input.current = field
    if (!field) return
    const saved = editorViews.get(key)
    appliedPosition.current = saved?.positionId ?? null
    if (!saved) return
    restoreEditorView(field, saved.view)
    const retry = pendingEditorScroll(field, saved.view)
    if (!retry) return
    scrollFrame.current = requestAnimationFrame(() => {
      scrollFrame.current = null
      if (input.current === field && appliedPosition.current === saved.positionId) retry()
    })
  }, [key])
  useEffect(() => {
    if (!showImage || editor.getSnapshot().base !== null) editor.setClient(client)
    if (!showImage) editor.start()
    return () => {
      queueMicrotask(() => fileEditors.release(key, editor))
    }
  }, [client, editor, key, showImage])
  const previousWorkspace = useRef({ editor, workspaceRevision })
  useEffect(() => {
    const previous = previousWorkspace.current
    previousWorkspace.current = { editor, workspaceRevision }
    if (!showImage && previous.editor === editor && previous.workspaceRevision !== workspaceRevision &&
        target.source === 'worktree') void editor.reloadIfClean()
  }, [editor, workspaceRevision, target.source, showImage])
  const lastWireframeRequest = useRef<string | undefined>(undefined)
  useEffect(() => {
    if (!target.wireframeRequest || lastWireframeRequest.current === target.wireframeRequest) return
    lastWireframeRequest.current = target.wireframeRequest
    setSourceKey(null)
    setLineJump(null)
    setFindOpen(false)
    void editor.reloadIfClean()
  }, [editor, target.wireframeRequest])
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
    revealEditorRange(field, offset, offset)
  }, [target.position?.id, sourceMounted, editor])
  useLayoutEffect(
    () =>
      registerSavePreview((report) => {
        const current = editor.getSnapshot()
        if (target.source === 'worktree' && current.base !== null) {
          void editor.save()
          return
        }
        const opening = showImage ? !image : current.loading
        report(desktopText(locale, opening ? 'files.could_not_save_opening' : 'files.could_not_save_read_only', {
          path: target.path,
        }))
      }),
    [editor, target.source, target.path, locale, showImage, image],
  )
  function openLineJump() {
    const field = input.current
    if (!field || state.base === null || showMarkdown) return
    if (activeJump) {
      lineInput.current?.focus()
      lineInput.current?.select()
      return
    }
    const origin = captureEditorView(field)
    const caret = origin.direction === 'backward' ? origin.start : origin.end
    setFindOpen(false)
    setLineJump({
      key: lineJumpKey,
      query: String(editorLineAt(field.value, caret)),
      invalid: false,
      origin,
    })
  }
  const openLineJumpRef = useRef(openLineJump)
  useLayoutEffect(() => { openLineJumpRef.current = openLineJump })
  const canJump = state.base !== null && !state.loading && !previewing
  useLayoutEffect(() => {
    if (!canJump) return
    return registerLineJump(() => openLineJumpRef.current())
  }, [lineJumpKey, canJump])
  const dirty = state.base !== null && state.text !== state.base
  const annotationPath = state.root ? annotationWorkspacePath(cwd, state.root, target.path) : null
  function saveAnnotation(passage: AnnotationPassage, comment: string | null) {
    if (!fileAnnotations) return
    const failed = (cause: unknown) =>
      setAnnotationError(cause instanceof Error ? cause.message : 'Could not save annotation.')
    try {
      void saveFilePassage(fileAnnotations, passage, comment).catch(failed)
      setAnnotationError(null)
    } catch (cause) {
      failed(cause)
    }
  }
  function openMarkdownLink(url: string) {
    setPreviewError(null)
    const file = state.root && markdownPreviewWorkspaceFile(state.root, target.path, url)
    if (file) {
      onOpen({
        ...target,
        path: file.path,
        position: file.position && { ...file.position, id: crypto.randomUUID() },
      })
    } else if (/^(?:https?:\/\/|mailto:)/i.test(url)) {
      void One.Linking.open(url).catch(() => setPreviewError('Could not open the link.'))
    } else setPreviewError('This link does not point to a file in this workspace.')
  }
  return (
    <section
      className={styles.panel}
      aria-label="File preview"
      onBlur={() => findKeys.current?.reset()}
      onKeyDown={(event) => {
        const field = input.current
        if (activeJump && event.target === field && event.key === 'Escape' &&
            !event.defaultPrevented && !event.nativeEvent.isComposing &&
            !event.ctrlKey && !event.metaKey && !event.altKey && !event.shiftKey) {
          event.preventDefault()
          event.stopPropagation()
          closeLineJump(true)
          return
        }
        const bar = findHandle.current
        const surface = field && event.target === field ? (bar ? 'editor' : 'closed') : bar?.surface(event.target)
        if (!surface) return
        const action = findKeys.current?.match(event.nativeEvent, surface)
        if (!action) return
        event.preventDefault()
        event.stopPropagation()
        if (action === 'prefix') return
        if ((action !== 'find' && action !== 'replace') || event.target !== field)
          return bar?.run(action)
        const selected = input.current
          ? input.current.value.slice(input.current.selectionStart ?? 0, input.current.selectionEnd ?? 0)
          : ''
        setFindSeed(selected && !selected.includes('\n') ? selected : '')
        setLineJump(null)
        setFindOpen(true)
        setFindFocus((value) => value + 1)
        setReplaceRequest(value => action === 'replace' && target.source === 'worktree' ? value + 1 : 0)
      }}
    >
      <div ref={body} className={styles.body}>
        <div className={styles.editor}>
          <header className={styles.header}>
            <FileTypeIcon name={target.path.split(/[\\/]/).pop() || target.path} size={13} />
            {target.source === 'worktree' && linkRoot ? (
              <CheckoutLinks key={key} client={client} root={linkRoot} local={daemon === 'local'} deferApps>
                <div className={styles.title}>
                  <ReviewFileLink file={{ path: target.path, label: target.path }} />
                </div>
              </CheckoutLinks>
            ) : (
              <span className={styles.title}>
                {target.path}
                {target.source === 'head'
                  ? ' (HEAD)'
                  : target.source === 'base' && state.origin === 'linked'
                    ? ' (project untracked file)'
                    : target.source === 'base'
                      ? ` (${target.ref})`
                      : ''}
              </span>
            )}
            {target.source === 'worktree' && dirty && <span>Unsaved</span>}
            <span className={styles.spacer} />
            {github?.scope === fileScope && (
              <GitHubLink className={styles.treeToggle}
                label={desktopText(locale, 'files.open_on_github')} url={github.url}>
                <img className={styles.github} src="/github.svg" alt="" />
              </GitHubLink>
            )}
            {target.source !== 'base' && (
              <button
                type="button"
                className={styles.treeToggle}
                aria-label={desktopText(locale, treeOpen ? 'files.hide_tree' : 'files.show_tree')}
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
            {(markdownFile || wireframeFile || svg) && (
              <button type="button" className={styles.treeToggle}
                aria-label={desktopText(locale, previewing ? 'files.edit_markdown_source'
                  : svg ? 'files.preview_image' : wireframeFile ? 'files.preview_wireframe' : 'files.preview_markdown')}
                aria-pressed={previewing}
                onClick={() => {
                  if (wireframeFile || svg) {
                    setPreviewPosition(target.position?.id)
                    setSourceKey(previewing ? key : null)
                    setFindOpen(false)
                    setLineJump(null)
                    return
                  }
                  const next = !showMarkdown
                  setMarkdownPreference({ ...markdownPreference, enabled: next })
                  setPreviewPosition(target.position?.id)
                  setPreviewError(null)
                  setFindOpen(false)
                  setLineJump(null)
                  if (markdownPreference.key) {
                    try { localStorage.setItem(markdownPreference.key, String(next)) } catch {}
                  }
                }}
              >
                <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor"
                  strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
                  {previewing
                    ? <path d="m15 5 4 4M3 21l5-1L21 7a2.83 2.83 0 0 0-4-4L4 16z" />
                    : <path d="M2 12s4-7 10-7 10 7 10 7-4 7-10 7S2 12 2 12Zm10-3a3 3 0 1 0 0 6 3 3 0 0 0 0-6Z" />}
                </svg>
              </button>
            )}
            <button type="button" onClick={onClose}>
              {desktopText(locale, 'common.close')}
            </button>
          </header>
          {activeJump && (
            <div className={styles.lineJumpBar}>
              <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor"
                strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
                <path d="M15 10l5 5-5 5M4 4v7a4 4 0 0 0 4 4h12" />
              </svg>
              <div className={styles.lineJumpInput} data-invalid={activeJump.invalid}>
                <Input
                  ref={lineInput}
                  className={findStyles.input}
                  aria-label={desktopText(locale, 'input.go_to_line')}
                  aria-invalid={activeJump.invalid}
                  placeholder={desktopText(locale, 'input.go_to_line')}
                  value={activeJump.query}
                  onValueChange={previewLine}
                  onKeyDown={(event) => {
                    if (event.nativeEvent.isComposing ||
                        (event.key !== 'Enter' && event.key !== 'Escape')) return
                    event.preventDefault()
                    event.stopPropagation()
                    closeLineJump(event.key === 'Escape')
                  }}
                />
              </div>
              <span className={styles.lineJumpCount} data-invalid={activeJump.invalid} role="status">
                {state.loading ? desktopText(locale, 'file_finder.loading')
                  : desktopText(locale, activeJump.invalid ? 'go_to_line.range' : 'go_to_line.count', { total: lineCount })}
              </span>
              <span className={findStyles.spacer} />
              <LineJumpButton type="button" aria-label={desktopText(locale, 'find.close')} onClick={() => closeLineJump(false)}>
                <FileFindIcon name="close" />
              </LineJumpButton>
            </div>
          )}
          {!showImage && findOpen && previousFindOwner.current === findOwnerKey && (
            <FileFind
              handle={findHandle}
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
          {state.error && (!showImage || dirty || state.uncertain) && <p role="alert">{state.error}</p>}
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
          {!showImage && fileAnnotations && target.source === 'worktree' && annotationPath && state.base !== null && (
            <AnnotationOffer
              key={JSON.stringify([daemon, cwd, taskId, target.path, privateTask, showMarkdown, showWireframe])}
              owner={body}
              markdown={showMarkdown}
              read={(event, click) => {
                if (showMarkdown) {
                  const root = preview.current
                  const target = event.type === 'keydown' ? document.activeElement : event.target as Node
                  if (!root || !root.contains(target) || state.text !== editor.getSnapshot().text) return null
                  const native = annotationSelection()
                  const selection = markdownSelection(native, root)
                  if (!selection) return click ? pressedFilePassage(
                    fileAnnotations, annotationPath, state.text, native, event.target as Element, click.option,
                  ) : null
                  const passage = markdownPassage(annotationPath, state.text, selection.text, selection.context)
                  if (!passage) {
                    if (event.type === 'keydown')
                      setAnnotationError('Select a longer passage to locate it in the file.')
                    return null
                  }
                  setAnnotationError(null)
                  if (event.type === 'pointerup' && !root.contains(document.activeElement)) root.focus()
                  return existingFilePassage(fileAnnotations, passage)
                }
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
                const passage = selectedFilePassage(
                  annotationPath,
                  text,
                  field.selectionStart,
                  field.selectionEnd,
                )
                return passage && existingFilePassage(fileAnnotations, passage)
              }}
              clear={() => {
                if (showMarkdown) return annotationSelection()?.removeAllRanges()
                const field = input.current
                if (field) field.setSelectionRange(field.selectionEnd, field.selectionEnd)
              }}
              focus={() => (showMarkdown ? preview.current : input.current)?.focus()}
              commit={saveAnnotation}
              remove={(passage) => saveAnnotation(passage, null)}
            />
          )}
          {annotationError && <p role="alert">{annotationError}</p>}
          {showImage ? (
            <FileImagePreview key={key} name={target.path} source={image?.source} error={image?.error} />
          ) : state.loading ? (
            <p role="status">Loading file…</p>
          ) : state.base === null ? (
            <button type="button" onClick={() => editor.retryLoad()}>
              Retry
            </button>
          ) : showWireframe && wireframeFile ? (
            <FileWireframeView key={lineJumpKey} owner={wireframeFile} path={target.path} text={state.text} />
          ) : showMarkdown ? (
            <div ref={preview} tabIndex={0} className={styles.markdown} aria-label="Markdown preview">
              {previewError && <p role="alert">{previewError}</p>}
              <Markdown userSelect="text" source={state.text} onLinkPress={openMarkdownLink} />
            </div>
          ) : target.source !== 'worktree' ? (
            <TextArea
              key={key}
              ref={attachInput}
              readOnly
              aria-label={`Read ${target.path}`}
              className={styles.readOnly}
              value={state.text}
            />
          ) : (
            <>
              <TextArea
                key={key}
                ref={attachInput}
                autoFocus
                aria-label={`Edit ${target.path}`}
                className={styles.input}
                value={state.text}
                onFocus={() => void editor.reloadIfClean()}
                onValueChange={editor.edit}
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
            projectName={projectName}
            key={JSON.stringify([owner, taskId, cwd])}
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

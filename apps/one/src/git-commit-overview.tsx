import {
  createContext,
  useContext,
  useEffect,
  useReducer,
  useRef,
  type Dispatch,
  type ReactNode,
} from 'react'
import { createButton } from 'onyxia/pandacss'
import { commitView, commitBody, type CommitView } from './git-commit-overview-state'
import { readCommitReview, splitReviewPatch } from './workspace-review-data'
import { GitFileDiff } from './git-file-diff'
import styles from './git-commit-overview.style'
import home from './desktop-home.style'

const Close = createButton(() => styles.close)
const Context = createContext<{
  view: CommitView | null
  dispatch: Dispatch<Parameters<typeof commitView>[1]>
} | null>(null)
export function useCommitOverview() {
  const context = useContext(Context)
  if (!context) throw new Error('Commit overview is outside the workspace.')
  return context
}

export function CommitOverviewProvider({ children }: { children: ReactNode }) {
  const [view, dispatch] = useReducer(commitView, null)
  const request = view?.request
  useEffect(() => {
    if (!request) return
    let active = true
    void (async () => {
      try {
        const data = await readCommitReview(request.client, request.cwd, request.commit.sha)
        if (!active) return
        const files = await splitReviewPatch(data.patch, () => active)
        if (active && files)
          dispatch({ type: 'loaded', request, files, completeContext: data.completeContext })
      } catch (cause) {
        if (active)
          dispatch({
            type: 'failed',
            request,
            error: cause instanceof Error ? cause.message : 'Could not load commit diff.',
          })
      }
    })()
    return () => {
      active = false
    }
  }, [request])
  return <Context.Provider value={{ view, dispatch }}>{children}</Context.Provider>
}

export function TaskOrCommit({ children }: { children: ReactNode }) {
  const { view, dispatch } = useCommitOverview()
  const pane = useRef<HTMLElement>(null)
  useEffect(() => {
    if (view) pane.current?.focus()
  }, [view?.request])
  const commit = view?.request.commit
  const file = view?.files?.[view.selected]
  function close() {
    if (!view) return
    dispatch({ type: 'close', request: view.request })
    view.request.restore()
  }
  return (
    <>
      <section
        aria-label="Task"
        className={view ? home.hiddenTerminalSurface : 'main-panel ' + home.mainPanel}
      >
        {children}
      </section>
      {view && commit && (
        <section
          ref={pane}
          tabIndex={-1}
          className={styles.pane}
          aria-label="Commit overview"
          onKeyDown={(event) => {
            if (event.key !== 'Escape' || event.nativeEvent.isComposing || event.defaultPrevented)
              return
            event.preventDefault()
            event.stopPropagation()
            close()
          }}
        >
          <header className={styles.header}>
            <span className={styles.sha}>{commit.sha.slice(0, 8)}</span>
            <span className={styles.subject}>{commit.subject}</span>
            <Close type="button" aria-label="Close commit overview" onClick={close}>
              <svg
                width="14"
                height="14"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                strokeWidth="2"
                strokeLinecap="round"
                aria-hidden="true"
              >
                <path d="M6 6l12 12M18 6 6 18" />
              </svg>
            </Close>
          </header>
          {commit.body && <div className={styles.body}>{commitBody(commit.body)}</div>}
          {view.error ? (
            <p role="alert" className={styles.status}>
              {view.error}
            </p>
          ) : !view.files ? (
            <p role="status" className={styles.status}>
              Loading diff…
            </p>
          ) : !file ? (
            <p className={styles.status}>No changes.</p>
          ) : (
            <>
              {!view.completeContext && (
                <p className={styles.status}>Some unchanged context is unavailable.</p>
              )}
              <GitFileDiff
                key={JSON.stringify([commit.sha, file.label])}
                path={file.label}
                patch={file.patch}
                change={file.change}
                completeContext={view.completeContext}
                fill
              />
            </>
          )}
        </section>
      )}
    </>
  )
}

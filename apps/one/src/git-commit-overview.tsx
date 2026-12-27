import { GitPanelEnabled } from './git-panel-toggle'
import { Tooltip } from 'one/ui'
import { NSWorkspace } from 'one/macos/AppKit'
import { commitGithubBase, commitIssueParts } from './git-commit-links'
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
import { commitBody } from './git-commit-text'
import { commitView, type CommitView } from './git-commit-overview-state'
import { readCommitReview, workspaceReviewFiles } from './workspace-review-data'
import { CommitFiles } from './git-commit-files'
import { prepareDiffFiles } from './git-diff-stack'
import styles from './git-commit-overview.style'
import home from './desktop-home.style'

function GitHubLink({
  url,
  label,
  children,
  className,
}: {
  url: string
  label: string
  children: ReactNode
  className: string
}) {
  return (
    <Tooltip.Root>
      <Tooltip.Trigger
        className={className}
        aria-label={label}
        onClick={() => NSWorkspace.shared.open(url)}
      >
        {children}
      </Tooltip.Trigger>
      <Tooltip.Popup className={styles.tooltip} side="bottom" sideOffset={6}>
        {label}
      </Tooltip.Popup>
    </Tooltip.Root>
  )
}

function commitText(text: string, base: string | null) {
  if (!base) return text
  return commitIssueParts(text, base).map((part, index) =>
    typeof part === 'string' ? (
      part
    ) : (
      <GitHubLink key={index} className={styles.issue} label={part.url} url={part.url}>
        {part.label}
      </GitHubLink>
    ),
  )
}
const ToggleAll = createButton(() => styles.toggleAll)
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
        const patches = await workspaceReviewFiles(request.client, request.cwd, data.patch, () => active)
        if (!active || !patches) return
        const files = await prepareDiffFiles(patches, data.completeContext, () => active)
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
    if (request.githubBase === undefined) {
      void commitGithubBase(request.client, request.cwd).then((githubBase) => {
        if (active && githubBase) dispatch({ type: 'origin', request, githubBase })
      })
    }
    return () => {
      active = false
    }
  }, [request])
  return <Context.Provider value={{ view, dispatch }}>{children}</Context.Provider>
}

export function TaskOrCommit({ children, hidden = false, terminalWidth }: { children: ReactNode; hidden?: boolean; terminalWidth?: number }) {
  const { view, dispatch } = useCommitOverview()
  const enabled = useContext(GitPanelEnabled)
  useEffect(() => {
    if (!enabled && view) dispatch({ type: 'close', request: view.request })
  }, [enabled, view, dispatch])
  const pane = useRef<HTMLElement>(null)
  useEffect(() => {
    if (view && !hidden) pane.current?.focus()
  }, [view?.request, hidden])
  const base = view?.githubBase ?? null
  const commit = view?.request.commit
  function close() {
    if (!view) return
    dispatch({ type: 'close', request: view.request })
    view.request.restore()
  }
  return (
    <>
      <section
        aria-label="Task"
        style={terminalWidth ? { paddingRight: terminalWidth } : undefined}
        className={view || hidden ? home.hiddenTerminalSurface : 'main-panel ' + home.mainPanel}
      >
        {children}
      </section>
      {!hidden && view && commit && (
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
            <span className={styles.subject}>{commitText(commit.subject, base)}</span>
            {view.files && view.files.length > 0 && (
              <ToggleAll
                type="button"
                onClick={() => dispatch({ type: 'toggle', request: view.request })}
              >
                {view.collapsed.size === view.files.length
                  ? 'Expand all files'
                  : 'Collapse all files'}
              </ToggleAll>
            )}
            {base && (
              <GitHubLink
                className={styles.close}
                label="View on GitHub"
                url={base + '/commit/' + encodeURIComponent(commit.sha)}
              >
                <img className={styles.github} src="/github.svg" alt="" />
              </GitHubLink>
            )}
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
          {commit.body && (
            <div className={styles.body}>{commitText(commitBody(commit.body), base)}</div>
          )}
          {view.error ? (
            <p role="alert" className={styles.status}>
              {view.error}
            </p>
          ) : !view.files ? (
            <p role="status" className={styles.status}>
              Loading diff…
            </p>
          ) : !view.files.length ? (
            <p className={styles.status}>No changes.</p>
          ) : (
            <>
              {view.files.some((file) => file.truncated) && (
                <p role="status" className={styles.status}>
                  Large diff · some lines omitted
                </p>
              )}
              {!view.completeContext && (
                <p className={styles.status}>Some unchanged context is unavailable.</p>
              )}
              <CommitFiles view={view} files={view.files} dispatch={dispatch} />
            </>
          )}
        </section>
      )}
    </>
  )
}

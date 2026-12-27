import { DesktopLanguage, desktopText } from './desktop-language'
import { GitActionIcon } from './git-action-icon'
import { GitPanelEnabled } from './git-panel-toggle'
import { Tooltip } from 'one/ui'
import { NSWorkspace } from 'one/macos/AppKit'
import { commitGithubBase, commitIssueParts } from './git-commit-links'
import {
  createContext,
  useContext,
  useEffect,
  useLayoutEffect,
  useReducer,
  useRef,
  type Dispatch,
  type ReactNode,
  type RefObject,
} from 'react'
import { createButton } from 'onyxia/pandacss'
import { commitBody } from './git-commit-text'
import {
  commitForCheckout,
  type CommitCheckout,
  commitView,
  type CommitView,
  type CommitRequest,
} from './git-commit-overview-state'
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
  const parts = commitIssueParts(text, base)
  if (parts.every((part) => typeof part === 'string')) return text
  return parts.map((part, index) =>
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
  historySearch: RefObject<HTMLInputElement | null>
  dismiss: (request: CommitRequest, focus?: () => void) => void
} | null>(null)
export function useCommitOverview() {
  const context = useContext(Context)
  if (!context) throw new Error('Commit overview is outside the workspace.')
  return context
}

export function CommitOverviewProvider({ children }: { children: ReactNode }) {
  const [view, dispatch] = useReducer(commitView, null)
  const request = view?.request
  const historySearch = useRef<HTMLInputElement>(null)
  const restore = useRef<(() => void) | null>(null)
  function dismiss(target: CommitRequest, focus = target.restore) {
    if (target !== request) return
    restore.current = focus
    dispatch({ type: 'close', request: target })
  }
  // The transcript is display:none until React commits the close. Never focus
  // an old request if another overview replaced it in the same update.
  useLayoutEffect(() => {
    const previous = restore.current
    restore.current = null
    if (!request) previous?.()
  }, [request])
  useEffect(() => {
    if (!request) return
    let active = true
    void (async () => {
      try {
        const data = await readCommitReview(request.client, request.cwd, request.commit.sha)
        if (!active) return
        const patches = await workspaceReviewFiles(
          request.client,
          request.cwd,
          data.patch,
          () => active,
        )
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
  return (
    <Context.Provider value={{ view, dispatch, dismiss, historySearch }}>
      {children}
    </Context.Provider>
  )
}

export function TaskOrCommit({
  checkout,
  gitVisible,
  focusTask,
  panelControls,
  children,
  hidden = false,
  terminalWidth,
}: {
  children: ReactNode
  checkout: CommitCheckout
  gitVisible: boolean
  focusTask: () => void
  panelControls: ReactNode
  hidden?: boolean
  terminalWidth?: number
}) {
  const { view: active, dispatch, dismiss } = useCommitOverview()
  const locale = useContext(DesktopLanguage)
  const enabled = useContext(GitPanelEnabled)
  // History unmounts when the sidebar hides. Transcript links have their own
  // lifetime and may refer to a previous checkout.
  const view = !enabled
    ? null
    : active?.request.history
      ? commitForCheckout(active, checkout)
      : active
  useLayoutEffect(() => {
    if (active && !view) dispatch({ type: 'close', request: active.request })
  }, [active, view, dispatch])
  const pane = useRef<HTMLElement>(null)
  const request = hidden ? undefined : view?.request
  const previous = useRef<CommitRequest | undefined>(undefined)
  useEffect(() => {
    if (
      request &&
      (!gitVisible ||
        (previous.current !== request && (!request.history || request.history.search)))
    )
      pane.current?.focus()
    previous.current = request
  }, [request, gitVisible])
  const base = view?.githubBase ?? null
  const commit = view?.request.commit
  const subject = commit && commitText(commit.subject, base)
  const closeLabel = desktopText(locale, 'common.close')
  function close() {
    if (view) dismiss(view.request, view.request.history && !gitVisible ? focusTask : undefined)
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
            <div className={styles.title}>
              <span className={styles.sha}>{commit.sha.slice(0, 8)}</span>
              {typeof subject === 'string' ? (
                <Tooltip.Root>
                  <Tooltip.Trigger render={<span />} className={styles.subject}>
                    {subject}
                  </Tooltip.Trigger>
                  <Tooltip.Popup className={styles.tooltip}>{subject}</Tooltip.Popup>
                </Tooltip.Root>
              ) : (
                <span className={styles.subject}>{subject}</span>
              )}
            </div>
            {view.files && (
              <ToggleAll
                type="button"
                onClick={() => dispatch({ type: 'toggle', request: view.request })}
              >
                {desktopText(
                  locale,
                  view.files.length && view.collapsed.size === view.files.length
                    ? 'diff.expand_all_files'
                    : 'diff.collapse_all_files',
                )}
              </ToggleAll>
            )}
            {base && (
              <GitHubLink
                className={styles.close}
                label={desktopText(locale, 'git_panel.view_on_github')}
                url={base + '/commit/' + encodeURIComponent(commit.sha)}
              >
                <img className={styles.github} src="/github.svg" alt="" />
              </GitHubLink>
            )}
            <Tooltip.Root>
              <Tooltip.Trigger
                render={<Close type="button" aria-label={closeLabel} onClick={close} />}
              >
                <GitActionIcon name="close" size={14} />
              </Tooltip.Trigger>
              <Tooltip.Popup className={styles.tooltip} side="bottom">
                {closeLabel}
              </Tooltip.Popup>
            </Tooltip.Root>
            {panelControls}
          </header>
          {commit.body && (
            <div className={styles.body}>{commitText(commitBody(commit.body), base)}</div>
          )}
          {view.error !== null ? (
            <div role="alert" className={styles.state}>
              {view.error}
            </div>
          ) : !view.files ? (
            <div
              role="status"
              className={styles.state}
              aria-label={desktopText(locale, 'diff.loading')}
            >
              <GitActionIcon name="loading" size={14} />
            </div>
          ) : !view.files.length ? (
            <div className={styles.state}>{desktopText(locale, 'diff.no_changes')}</div>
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

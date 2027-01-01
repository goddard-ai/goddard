import { GitActionIcon } from './git-action-icon'
import { DesktopLanguage, desktopText } from './desktop-language'
import { appearanceIcons } from './appearance-icons'
import { commandIcons } from './command-icons'
import { useWorkspaceShortcutHint } from './desktop-shortcuts.macos'
import { editorKey, fileEditors, type FileEditorScope } from './git-file-editors'
import { FileTypeIcon } from './file-type-icon-view'
import type { TaskReviews } from './git-reviewed-patch'
import type { GitFileTarget } from './git-file-content'
import { pinnedBossTab, type PanelTab, type SavedReviewSource } from './panel-tabs'
import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useRef,
  useSyncExternalStore,
} from 'react'
import { Menu, Tooltip } from 'one/ui'
import home from './desktop-home.style'
import { createButton } from 'onyxia/pandacss'
import { DesktopSidePanel } from './desktop-side-panel'
import { panelChoices, type PanelChoice } from './task-panel'
import styles from './surface-chooser.style'

const Card = createButton(styles.card)
const paths = {
  bossGoals: 'M22 12a10 10 0 1 1-20 0 10 10 0 1 1 20 0M18 12a6 6 0 1 1-12 0 6 6 0 1 1 12 0M14 12a2 2 0 1 1-4 0 2 2 0 1 1 4 0',
  bossResources: 'M4 2h16a2 2 0 0 1 2 2v4a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2ZM4 14h16a2 2 0 0 1 2 2v4a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2v-4a2 2 0 0 1 2-2ZM6 6h.01M6 18h.01',
  bossCommits: 'M2 12h5m10 0h5M17 12a5 5 0 1 1-10 0 5 5 0 1 1 10 0',
  background: 'M5 3h14a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2M7 8l4 4-4 4m6 0h4',
  pullRequest: 'M21 18a3 3 0 1 1-6 0 3 3 0 1 1 6 0M9 6a3 3 0 1 1-6 0 3 3 0 1 1 6 0M13 6h3a2 2 0 0 1 2 2v7M6 9v12',
  paste: 'M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8zM14 2v6h6',
  browser: 'M21 12a9 9 0 1 1-18 0 9 9 0 1 1 18 0M3 12h18M12 3q-8 9 0 18 8-9 0-18',
  terminal: 'm4 5 7 7-7 7m9 0h7',
  files: 'M3 6a2 2 0 0 1 2-2h5l2 3h7a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z',
  review:
    'M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8zM14 2v6h6M8 12h6m-3-3v6m-3 3h6',
}
export const SurfaceActions = createContext<{
  tabs: PanelTab[]
  commitReviews: TaskReviews | null
  editorScope?: FileEditorScope
  active: string | undefined
  rememberSource: (id: string, source: SavedReviewSource) => void
  openDocument: (owner: string, target: GitFileTarget, finder: boolean) => void
  rememberFile: (id: string, owner: string, target: GitFileTarget | null, dirty?: boolean) => void
  select: (tab: PanelTab) => void
  close: (tab: PanelTab) => void
  choices: ReturnType<typeof panelChoices>
  choose: (id: PanelChoice) => void
} | null>(null)

function FileTabButton({
  id,
  path,
  label,
  active,
  select,
}: {
  id: string
  path: string
  label: string
  active: boolean
  select: () => void
}) {
  const subscribe = useCallback((notify: () => void) => fileEditors.watch(id, notify), [id])
  const pending = useSyncExternalStore(
    subscribe,
    () => fileEditors.pending(id),
    () => false,
  )
  const shortcut = useWorkspaceShortcutHint('save')
  const hint = shortcut ? 'Unsaved changes — ' + shortcut + ' to save' : 'Unsaved changes'
  return (
    <Tooltip.Root>
      <Tooltip.Trigger
        className={styles.select}
        aria-label={pending ? label + ', ' + hint : label}
        aria-pressed={active}
        onClick={select}
      >
        <FileTypeIcon name={path} size={13} />
        <span className={styles.title}>{label}</span>
        {pending && <span aria-hidden="true" className={styles.dirty} />}
      </Tooltip.Trigger>
      {pending && (
        <Tooltip.Popup className={styles.tooltip} side="bottom" sideOffset={6}>
          {hint}
        </Tooltip.Popup>
      )}
    </Tooltip.Root>
  )
}

export function SurfaceStrip({ focusActive = false }: { focusActive?: boolean } = {}) {
  const locale = useContext(DesktopLanguage)
  const actions = useContext(SurfaceActions)
  const current = useRef<HTMLDivElement>(null)
  useEffect(() => {
    current.current?.scrollIntoView({ block: 'nearest', inline: 'nearest' })
    if (focusActive) current.current?.querySelector('button')?.focus()
  }, [actions?.active, focusActive])
  if (!actions?.active) return null
  let pasteIndex = 0
  return (
    <div className={styles.strip} role="group" aria-label="Right panel tabs">
      {actions.tabs.map((tab) => {
        const active = actions.active === tab.id
        const editorScope = tab.kind === 'employeeFile' ? tab.editor : actions.editorScope
        const label =
          tab.label ||
          (tab.kind === 'git' ? desktopText(locale, 'git_panel.title') : tab.kind === 'paste'
            ? desktopText(locale, 'composer.pasted_block')
            : tab.kind === 'browser'
              ? tab.url.replace(/^https:\/\//, '') || 'Browser'
              : tab.kind === 'files'
                ? 'Files'
                : tab.kind === 'review'
                  ? 'Review'
                  : 'Terminal')
        const accessibleLabel = tab.kind === 'paste' ? `${label} ${++pasteIndex}` : label
        return (
          <div
            key={tab.id}
            ref={active ? current : undefined}
            className={styles.tab}
            data-active={active}
          >
            {editorScope && tab.file?.target.source === 'worktree' ? (
              <FileTabButton
                id={editorKey(editorScope, tab.file.target)}
                path={tab.file.target.path}
                label={label}
                active={active}
                select={() => actions.select(tab)}
              />
            ) : (
              <button
                type="button"
                className={styles.select}
                aria-pressed={active}
                aria-label={accessibleLabel}
                onClick={() => actions.select(tab)}
              >
                {tab.kind === 'employee' || tab.kind === 'sideChat' ? appearanceIcons.employeeChat(13) : tab.kind === 'terminal' && tab.commandIcon && commandIcons[tab.commandIcon] ? (
                  commandIcons[tab.commandIcon](13)
                ) : tab.kind === 'plan' || tab.kind === 'planFile' ? (
                  <FileTypeIcon name={tab.path} size={13} />
                ) : tab.kind === 'git' ? (
                  <GitActionIcon name="branch" size={13} />
                ) : tab.file ? (
                  <FileTypeIcon name={tab.file.target.path} size={13} />
                ) : (
                  <svg
                    width="13"
                    height="13"
                    viewBox="0 0 24 24"
                    fill="none"
                    stroke="currentColor"
                    strokeWidth="2"
                    strokeLinecap="round"
                    strokeLinejoin="round"
                    aria-hidden="true"
                  >
                    <path d={paths[tab.kind === 'submittedDiff' ? 'review' : tab.kind === 'employeeFile' ? 'files' : tab.kind]} />
                  </svg>
                )}
                <span className={styles.title}>{label}</span>
              </button>
            )}
            {tab.kind !== 'plan' && !pinnedBossTab(tab) && (
              <button
                type="button"
                className={styles.close}
                aria-label={desktopText(locale, 'right_panel.close_tab', { title: accessibleLabel })}
                onClick={() => actions.close(tab)}
              >
                <svg
                  width="12"
                  height="12"
                  viewBox="0 0 24 24"
                  fill="none"
                  stroke="currentColor"
                  strokeWidth="2"
                  strokeLinecap="round"
                  aria-hidden="true"
                >
                  <path d="M6 6l12 12M6 18 18 6" />
                </svg>
              </button>
            )}
          </div>
        )
      })}
      {!!actions.choices.length && <SurfaceMenu />}
    </div>
  )
}

function SurfaceMenu() {
  const actions = useContext(SurfaceActions)
  if (!actions) return null
  return (
    <Menu.Root>
      <Menu.Trigger aria-label="Add panel tab" className={styles.add}>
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
          <path d="M12 5v14M5 12h14" />
        </svg>
      </Menu.Trigger>
      <Menu.Popup className={home.taskMenu}>
        {actions.choices.map(({ id, label }) => (
          <Menu.Item key={id} className={home.taskMenuItem} onClick={() => actions.choose(id)}>
            <svg
              width="14"
              height="14"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth="2"
              strokeLinecap="round"
              strokeLinejoin="round"
              aria-hidden="true"
            >
              <path d={paths[id]} />
            </svg>
            {label}
          </Menu.Item>
        ))}
      </Menu.Popup>
    </Menu.Root>
  )
}

export function SurfaceChooser() {
  const actions = useContext(SurfaceActions)
  if (!actions) return null
  const { choices, choose } = actions
  return (
    <DesktopSidePanel aria-label="Open a surface" tabIndex={-1} className={styles.panel}>
      <div className={styles.content}>
        <span className={styles.heading}>Open a surface</span>
        <span className={styles.subtitle}>Choose what to show in the right panel</span>
        {[0, 2].map(
          (start) =>
            start < choices.length && (
              <div className={styles.row} key={start}>
                {choices.slice(start, start + 2).map(({ id, label, description }) => (
                  <Card key={id} type="button" onClick={() => choose(id)}>
                    <svg
                      width="18"
                      height="18"
                      viewBox="0 0 24 24"
                      fill="none"
                      stroke="currentColor"
                      strokeWidth="2"
                      strokeLinecap="round"
                      strokeLinejoin="round"
                      aria-hidden="true"
                    >
                      <path d={paths[id]} />
                    </svg>
                    <span className={styles.label}>{label}</span>
                    <span className={styles.description}>{description}</span>
                  </Card>
                ))}
              </div>
            ),
        )}
      </div>
    </DesktopSidePanel>
  )
}

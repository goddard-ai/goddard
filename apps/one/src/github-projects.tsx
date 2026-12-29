import { useContext, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import type { IssueSummary, PullRequestSummary, WakuClient, WorkItemQueryState } from '@waku/client'
import type { CreatedIssue } from './github-new-issue'
import { ProjectsReviewPage, type ReviewKeys } from './projects-review-page'
import { githubActivity } from './github-activity'
import { GithubActivityPage } from './github-activity-page'
import type { GithubProject } from './github-project-owner'
import { One } from 'one'
import { NSWorkspace } from 'one/macos/AppKit'
import { GitRowMenu } from './git-row-menu'
import { GitActionIcon } from './git-action-icon'
import { commandIcons } from './command-icons'
import { InboxIcon } from './github-inbox-icons'
import { githubProjectActions } from './github-project-actions'
import { VirtualList } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import {
  projectTabs as tabs,
  type ProjectTab as TabName,
  type createProjectsViews,
} from './projects-views'
import { useSnapshot } from 'onyxia/valtio'
import { appearanceIcons as icons } from './appearance-icons'
import { DesktopLanguage, desktopText } from './desktop-language'
import {
  projectBrowsers,
  type githubBrowser,
  filterGithubRows,
  repositoryHint,
  githubItemUrl,
} from './github-browser'
import { GithubInboxDetail } from './github-inbox-detail'
import { readInboxDetail, type InboxDetail } from './github-inbox-detail-data'
import { useGitShortcuts } from './use-git-shortcuts'
import { sidebarAge } from './sidebar-age'
import { githubItemState } from './github-detail-rows'
import common from './github-inbox-page.style'
import colors from './task-row.style'
import styles from './github-projects.style'

const Row = createButton(() => styles.row)
const Tab = createButton(() => styles.tab)
const Refresh = createButton(() => common.action)
type Issue = Omit<IssueSummary, 'labels' | 'assignees'> & { labels: readonly string[] }
type Entry = Issue | PullRequestSummary
type Props = {
  views: ReturnType<typeof createProjectsViews>
  openRun?(item: InboxDetail, run: number): void
  requestedIssue?: CreatedIssue
  consumeIssue(): void
  requestedRun?: { run: number; client: WakuClient }
  consumeRun(): void
  review: boolean
  release(prompt: string, current: () => boolean): Promise<void>
  activity: boolean
  browsing: boolean
  client: WakuClient | null
  owner: string | null
  projects: readonly GithubProject[]
  project: GithubProject
  valid(): boolean
  choose(id: string): void
  close(): void
  startFromRow(prompt: string): void
  notify(message: string): void
  startTask(item: InboxDetail, checks: boolean): void
  fixTask(item: InboxDetail, repo: string, current: () => boolean): Promise<void>
}
const indicators = {
  passing: [icons.passing, colors.checkPassing],
  pending: [icons.hourglass, colors.checkPending],
  failing: [icons.failing, colors.checkFailing],
  approved: [icons.passing, colors.checkPassing],
  changesRequested: [icons.changesRequested, colors.checkFailing],
  reviewRequired: [icons.reviewRequired, colors.checkPending],
} as const

function ProjectRow({
  entry,
  open,
  webUrl,
  startFromRow,
  notify,
}: Pick<Props, 'startFromRow' | 'notify'> & { entry: Entry; webUrl: string; open(): void }) {
  const locale = useContext(DesktopLanguage)
  const pull = 'isDraft' in entry ? entry : undefined
  const state = githubItemState(entry, locale)
  const meta = [
    entry.author,
    pull?.headBranch && pull.headBranch + ' → ' + pull.baseBranch,
    entry.updatedAt != null && sidebarAge(entry.updatedAt * 1000, Date.now(), locale),
  ]
    .filter(Boolean)
    .join(' · ')
  const actions = githubProjectActions(locale, webUrl, pull ? 'pullRequest' : 'issue', entry, {
    start: startFromRow,
    notify,
    open: (url) => NSWorkspace.shared.open(url),
    copy: (url) => One.Clipboard.setString(url),
  })
  const row = (
    <Row onClick={open}>
      <span className={colors[state.color]} role="img" aria-label={state.label}>
        {icons[state.icon](13)}
      </span>
      <span>#{entry.number}</span>
      <span className={styles.title}>{entry.title}</span>
      {'labels' in entry &&
        entry.labels.slice(0, 3).map((label) => (
          <span key={label} className={styles.label}>
            {label}
          </span>
        ))}
      {[pull?.checkStatus, pull?.reviewDecision].map((status) => {
        if (!status) return null
        const [icon, ink] = indicators[status]
        return (
          <span key={status} className={ink} role="img" aria-label={status}>
            {icon(12)}
          </span>
        )
      })}
      {pull?.additions != null && pull.deletions != null && (
        <span>
          +{pull.additions}/-{pull.deletions}
        </span>
      )}
      <span className={styles.meta}>{meta}</span>
    </Row>
  )
  if (!actions.length) return row
  return (
    <GitRowMenu
      label={'#' + entry.number + ' ' + entry.title}
      actions={actions.map(({ icon, ...action }) => ({
        ...action,
        icon:
          icon === 'plus' ? (
            commandIcons.plus(14)
          ) : icon === 'copy' ? (
            <GitActionIcon name="copy" size={14} />
          ) : (
            <InboxIcon name="external" />
          ),
      }))}
    >
      {row}
    </GitRowMenu>
  )
}

export function ProjectsSidebar({ open, toggle }: { open: boolean; toggle(): void }) {
  return (
    <button
      type="button"
      className={open ? [common.sidebar, common.selected].join(' ') : common.sidebar}
      aria-current={open ? 'page' : undefined}
      onClick={toggle}
    >
      {icons.projects(16)}
      {desktopText(useContext(DesktopLanguage), 'sidebar.projects')}
    </button>
  )
}

export function GithubProjects(props: Props) {
  const { activity, browsing, client, project, projects, choose, close, owner } = props
  const locale = useContext(DesktopLanguage)
  const t = (key: Parameters<typeof desktopText>[1]) => desktopText(locale, key)
  const scope = JSON.stringify([owner, project.id, project.path])
  const view = props.views(scope)
  const filters = useSnapshot(view.filters)
  const available = tabs.filter((name) =>
    name === 'review' ? props.review : name === 'activity' ? activity : browsing,
  )
  const previous = filters.tab
  const tab = previous && available.includes(previous) ? previous : (available[0] ?? 'issues')
  const enabled = available.length > 0
  const filter = filters[tab] ?? ''
  const picker = useRef<HTMLSelectElement>(null)
  const input = useRef<HTMLInputElement>(null)
  const reviewKeys = useRef<ReviewKeys | null>(null)
  const shortcuts = useGitShortcuts('ProjectsPage', scope)
  const browsers = useMemo(projectBrowsers, [browsing, enabled])
  const activities = useMemo(() => new Map<string, ReturnType<typeof githubActivity>>(), [activity])
  const feed = useMemo(() => {
    if (!activity || tab !== 'activity') return
    const cached = activities.get(scope)
    if (cached) return cached
    const created = githubActivity(project.path)
    activities.set(scope, created)
    return created
  }, [activities, scope, tab, activity])
  useLayoutEffect(() => {
    if (props.requestedRun == null) return
    props.consumeRun()
    if (!activity || client !== props.requestedRun.client || !props.valid()) return
    const controller = activities.get(scope) ?? githubActivity(project.path)
    controller.state.selected = { run: props.requestedRun.run }
    activities.set(scope, controller)
    setDetail(undefined)
    view.filters.tab = 'activity'
  }, [props.requestedRun])
  const browser =
    enabled && tab !== 'review' ? browsers(scope, project.path, client, view.query) : undefined
  const [detail, setDetail] = useState<Target>()
  useLayoutEffect(() => {
    setDetail(undefined)
    if (enabled && client) input.current?.focus()
    else picker.current?.focus()
  }, [scope, tab, client, enabled])
  useLayoutEffect(() => {
    const issue = props.requestedIssue
    if (!issue) return
    if (
      !browsing ||
      !issue.number ||
      issue.target.project?.key !== project.key ||
      client !== issue.target.client ||
      !props.valid() ||
      !issue.target.current()
    ) {
      props.consumeIssue()
      NSWorkspace.shared.open(issue.url)
      return
    }
    if (tab !== 'issues') {
      view.filters.tab = 'issues'
      return
    }
    props.consumeIssue()
    setDetail({ kind: 'issue', number: issue.number, expectedUrl: issue.url })
  }, [props.requestedIssue, tab, scope, browsing, client])
  useEffect(() => {
    if (browser && client?.connected && props.valid()) void browser.refresh(browsing)
    return () => browser?.cancel()
  }, [browser, client?.connected, browsing, tab])
  const change = (next: TabName) => {
    if (next !== tab && available.includes(next)) {
      setDetail(undefined)
      view.filters.tab = next
    }
  }
  const back = () => {
    setDetail(undefined)
    queueMicrotask(() => input.current?.focus())
  }
  const field = tab === 'activity' ? t('activity.filter') : t(`projects.filter_${tab}`)
  const search = (
    <label className={styles.filter}>
      {icons.search(12)}
      <input
        ref={input}
        className={common.filter}
        aria-label={field}
        placeholder={field}
        value={filter}
        onChange={(e) => {
          view.filters[tab] = e.target.value
        }}
      />
    </label>
  )
  return (
    <section
      className={common.page}
      aria-label={t('sidebar.projects')}
      onBlur={shortcuts.reset}
      onKeyDown={(event) => {
        const editing = event.target === input.current
        if (detail) return
        const action = shortcuts.match(event, event.nativeEvent.isComposing, editing)
        if (!action || (!enabled && action !== 'dismissProjects')) return
        if (action === 'dismissProjects') {
          if (editing && filter) view.filters[tab] = ''
          else if (!reviewKeys.current?.('dismissProjects')) close()
        } else if (action === 'issues') change('issues')
        else if (action === 'pulls') change('pull_requests')
        else if (action === 'activity') change('activity')
        else if (action === 'review') change('review')
        else if (action === 'selectReview' && (editing || !reviewKeys.current?.('selectReview'))) return
        else if (action === 'filterProjects') input.current?.focus()
        event.preventDefault()
        event.stopPropagation()
      }}
    >
      <div className={styles.header}>
        <select
          className={styles.selector}
          ref={picker}
          aria-label={t('sidebar.projects')}
          value={project.key}
          onChange={(e) => {
            setDetail(undefined)
            choose(e.target.value)
          }}
        >
          {projects.map((p) => (
            <option key={p.key} value={p.key}>
              {p.name || p.path}
            </option>
          ))}
        </select>
        {enabled && (
          <div className={styles.tabs}>
            {available.map((name) => (
              <Tab key={name} aria-pressed={name === tab} onClick={() => change(name)}>
                {name === 'review'
                  ? t('projects.tab_review')
                  : name === 'activity'
                    ? t('activity.tab')
                    : t(`github.tab_${name}`)}
              </Tab>
            ))}
          </div>
        )}
      </div>
      <div className={common.content}>
        {tab === 'review' ? (
          <ProjectsReviewPage
            key={scope}
            client={client}
            cwd={project.path}
            valid={props.valid}
            keys={reviewKeys}
            view={view}
            search={search}
            filter={filter}
            release={props.release}
            notify={props.notify}
          />
        ) : browser && feed ? (
          <GithubActivityPage
            key={scope}
            activity={feed}
            browser={browser}
            client={client}
            valid={props.valid}
            search={search}
            filter={filter}
            browsing={browsing}
          />
        ) : browser && tab !== 'activity' ? (
          <Repository
            key={scope}
            {...props}
            browser={browser}
            rememberQuery={(query) => {
              view.query = query
            }}
            tab={tab}
            filter={filter}
            detail={detail}
            back={back}
            open={setDetail}
            search={search}
          />
        ) : (
          <div className={common.empty}>
            {t(enabled ? 'github.unavailable' : 'projects.no_enabled_tabs')}
          </div>
        )}
      </div>
    </section>
  )
}

type Target = { kind: InboxDetail['kind']; number: number; expectedUrl?: string }
function Repository(
  props: Props & {
    browser: ReturnType<typeof githubBrowser>
    rememberQuery(query: WorkItemQueryState): void
    tab: Exclude<TabName, 'activity' | 'review'>
    filter: string
    search: React.ReactNode
    detail?: Target
    open(target: Target): void
    back(): void
  },
) {
  const { browser, tab, search, filter, detail, open, client } = props
  const state = useSnapshot(browser.state)
  const locale = useContext(DesktopLanguage)
  const t = (key: Parameters<typeof desktopText>[1]) => desktopText(locale, key)
  const list: readonly Entry[] | null | undefined = tab === 'issues' ? state.issues : state.pulls
  const rows = useMemo(() => filterGithubRows<Entry>(list ?? [], filter), [list, filter])
  const hint =
    (!client && !state.repository ? 'github.unavailable' : repositoryHint(state.repository)) ??
    (list === undefined
      ? 'github.loading'
      : list === null
        ? 'github.unavailable'
        : !rows.length
          ? filter.trim()
            ? 'github.no_matches'
            : tab === 'issues'
              ? 'github.no_issues'
              : 'github.no_pull_requests'
          : null)
  const repo = state.repository?.repo
  const expected = detail?.expectedUrl
  const mismatch =
    expected &&
    state.repository &&
    (!repo || githubItemUrl(repo.webUrl, 'issue', detail.number) !== expected)
  useEffect(() => {
    if (mismatch && expected) {
      props.back()
      NSWorkspace.shared.open(expected)
    }
  }, [mismatch, expected])
  if (detail && repo && client && !mismatch)
    return (
      <ProjectDetail
        key={detail.kind + '-' + detail.number}
        {...props}
        client={client}
        target={detail}
        repo={repo.owner + '/' + repo.name}
        webUrl={repo.webUrl}
      />
    )
  return (
    <>
      <div className={common.toolbar}>
        {search}
        <span className={common.spacer} />
        <select
          className={styles.selector}
          aria-label={t(`github.state_${state.query}`)}
          disabled={!client}
          value={state.query}
          onChange={(e) => {
            const query = e.target.value as WorkItemQueryState
            props.rememberQuery(query)
            void browser.setQuery(query)
          }}
        >
          {(['open', 'closed', 'all'] as const).map((name) => (
            <option key={name} value={name}>
              {t(`github.state_${name}`)}
            </option>
          ))}
        </select>
        <Refresh
          disabled={!client}
          aria-label={t('github.refresh')}
          onClick={() => void browser.refresh()}
        >
          {icons.refresh(13)}
        </Refresh>
      </div>
      {hint ? (
        <div className={common.empty} role="status">
          {t(hint)}
        </div>
      ) : (
        <VirtualList
          key={tab}
          items={rows}
          estimatedRowHeight={30}
          style={{ flex: 1, minHeight: 0 }}
          itemKey={(entry) => String(entry.number)}
          renderItem={(entry) => (
            <ProjectRow
              entry={entry}
              webUrl={repo?.webUrl ?? ''}
              startFromRow={props.startFromRow}
              notify={props.notify}
              open={() => {
                if (!client || !props.valid()) return props.notify(t('github.unavailable'))
                open({ kind: tab === 'issues' ? 'issue' : 'pullRequest', number: entry.number })
              }}
            />
          )}
        />
      )}
    </>
  )
}

function ProjectDetail({
  openRun,
  valid,
  client,
  project,
  owner,
  target,
  repo,
  webUrl,
  back,
  startTask,
  fixTask,
}: Props & {
  client: WakuClient
  target: Target
  repo: string
  webUrl: string
  back(): void
}) {
  const locale = useContext(DesktopLanguage)
  const [item, setItem] = useState<InboxDetail | null>(null)
  const [failed, setFailed] = useState(false)
  const [revision, refresh] = useState(0)
  const active = useRef(false)
  const current = () => active.current && client.connected && valid()
  const url = githubItemUrl(webUrl, target.kind, target.number)
  useLayoutEffect(() => {
    active.current = true
    return () => {
      active.current = false
    }
  }, [client])
  useEffect(() => {
    let live = true
    setFailed(false)
    void readInboxDetail(client, project, target.kind, target.number, () => live && current()).then(
      (value) => {
        if (!live) return
        if (
          !value ||
          value.detail.summary.number !== target.number ||
          !url ||
          value.detail.summary.url !== url
        )
          setFailed(true)
        else setItem(value)
      },
      () => {
        if (live) setFailed(true)
      },
    )
    return () => {
      live = false
    }
  }, [client, project.id, project.path, target, revision, url])
  const failure = failed ? desktopText(locale, 'github.unavailable') : null
  if (!url)
    return (
      <button className={common.action} onClick={back}>
        {desktopText(locale, 'github.back_to_list')}
      </button>
    )
  return (
    <GithubInboxDetail
      openRun={openRun}
      client={client}
      owner={owner}
      thread={{ repo, repoUrl: webUrl, url }}
      current={current}
      back={back}
      backLabel={desktopText(locale, 'github.back_to_list')}
      result={item}
      error={item ? null : failure}
      refreshError={item ? failure : null}
      refresh={() => refresh((n) => n + 1)}
      startTask={startTask}
      fixTask={(value) => fixTask(value, repo, current)}
    />
  )
}

import { useContext, useEffect, useLayoutEffect, useRef, type ReactNode } from 'react'
import { createButton } from 'onyxia/pandacss'
import { useSnapshot } from 'onyxia/valtio'
import type { WakuClient } from '@waku/client'
import { appearanceIcons as icons } from './appearance-icons'
import { DesktopLanguage, desktopText } from './desktop-language'
import { activityLines, activityRows, runAppearance, type githubActivity } from './github-activity'
import { repositoryHint, type githubBrowser } from './github-browser'
import styles from './github-activity-page.style'
import common from './github-inbox-page.style'

const Row = createButton(() => styles.row)
const Refresh = createButton(() => common.action)
const symbols = {
  success: icons.closedIssue,
  failure: icons.failing,
  active: icons.running,
  muted: icons.dirty,
  default: icons.dirty,
}

function Lines({ text, kind }: { text: string; kind: 'log' | 'release' }) {
  const locale = useContext(DesktopLanguage)
  const { lines, truncated } = activityLines(text, kind)
  const omitted = truncated && <div>{desktopText(locale, 'activity.truncated')}</div>
  return (
    <>
      {kind === 'log' && omitted}
      {lines.map((line, index) => (
        <div key={index}>{line}</div>
      ))}
      {kind === 'release' && omitted}
    </>
  )
}

function ActivityDetails({ activity }: { activity: ReturnType<typeof githubActivity> }) {
  const { detail } = useSnapshot(activity.state)
  const locale = useContext(DesktopLanguage)
  const t = (key: Parameters<typeof desktopText>[1]) => desktopText(locale, key)
  if (!detail) return <div>{t(detail === null ? 'activity.unavailable' : 'activity.loading')}</div>
  if ('tagName' in detail)
    return (
      <div className={styles.detail}>
        <div className={styles.detailTitle}>{detail.tagName}</div>
        <Lines text={detail.body ?? ''} kind="release" />
        {detail.assets.length > 0 && <div className={styles.detailTitle}>{t('activity.assets')}</div>}
        {detail.assets.map((asset, i) => (
          <div key={i}>
            {asset.name} · {asset.size} bytes
          </div>
        ))}
      </div>
    )
  return (
    <div className={styles.detail} data-run="true">
      <div className={styles.detailTitle}>
        {detail.name} · {runAppearance(detail).status}
      </div>
      {detail.jobs.map((job, i) => (
        <div className={styles.detail} data-run="true" key={i}>
          <div>
            {job.name} · {job.conclusion ?? job.status}
          </div>
          {job.steps.map((step, j) => (
            <div key={j}>
              {'    '}
              {step.name} · {step.conclusion ?? step.status}
            </div>
          ))}
        </div>
      ))}
      {detail.failedLog != null ? (
        <>
          <div className={styles.detailTitle}>{t('activity.failed_log')}</div>
          <Lines text={detail.failedLog} kind="log" />
        </>
      ) : (
        detail.conclusion === 'failure' && <div>{t('activity.log_unavailable')}</div>
      )}
    </div>
  )
}

export function GithubActivityPage({
  activity,
  browser,
  client,
  valid,
  search,
  filter,
  browsing,
}: {
  activity: ReturnType<typeof githubActivity>
  browser: ReturnType<typeof githubBrowser>
  client: WakuClient | null
  valid(): boolean
  search: ReactNode
  filter: string
  browsing: boolean
}) {
  const locale = useContext(DesktopLanguage)
  const t = (key: Parameters<typeof desktopText>[1]) => desktopText(locale, key)
  const state = useSnapshot(activity.state)
  const { repository } = useSnapshot(browser.state)
  const hint = repositoryHint(repository)
  const scroll = useRef<HTMLDivElement>(null)
  useLayoutEffect(() => {
    if (scroll.current) scroll.current.scrollTop = 0
  }, [state.detailVersion])
  useEffect(() => {
    if (client?.connected) return activity.start(client, valid)
  }, [client, client?.connected, activity])
  function section(name: 'releases' | 'runs', rows: ReactNode[] | null | undefined) {
    return (
      <div className={styles.section}>
        <div className={styles.heading}>
          {t(`activity.${name}`)}
          {rows && <span className={styles.count}>{rows.length}</span>}
        </div>
        {rows?.length ? (
          <div className={styles.rows}>{rows}</div>
        ) : (
          <div>
            {t(
              rows === undefined
                ? 'activity.loading'
                : rows === null
                  ? 'activity.unavailable'
                  : `activity.no_${name}`,
            )}
          </div>
        )}
      </div>
    )
  }
  const releases =
    state.releases &&
    activityRows(state.releases, filter).map((entry) => {
      const same = !entry.name.trim() || entry.name.trim().toLowerCase() === entry.tagName.toLowerCase()
      const date = entry.publishedAt
      return (
        <Row
          key={entry.tagName}
          disabled={!client}
          aria-pressed={
            !!state.selected && 'tag' in state.selected && state.selected.tag === entry.tagName
          }
          onClick={() => void activity.select({ tag: entry.tagName })}
        >
          {icons.release(13)}
          <span className={styles.title}>{same ? entry.tagName : entry.name}</span>
          {!same && <span className={styles.subtitle}>{entry.tagName}</span>}
          {(entry.isDraft || entry.isPrerelease) && (
            <span className={styles.badge} data-tone={entry.isDraft ? 'default' : 'active'}>
              {t(entry.isDraft ? 'activity.draft' : 'activity.prerelease')}
            </span>
          )}
          <span className={styles.date}>{date && date.length >= 10 ? date.slice(0, 10) : ''}</span>
        </Row>
      )
    })
  const runs =
    state.runs &&
    activityRows(state.runs, filter).map((entry) => {
      const title = entry.name.trim() ? entry.name : entry.displayTitle
      const subtitle = [
        entry.displayTitle.trim() &&
          entry.displayTitle.toLowerCase() !== title.toLowerCase() &&
          entry.displayTitle,
        entry.headBranch?.trim() && entry.headBranch,
      ]
        .filter(Boolean)
        .join(' · ')
      const { status, tone } = runAppearance(entry)
      const date = entry.createdAt
      return (
        <Row
          key={entry.databaseId}
          disabled={!client}
          aria-pressed={
            !!state.selected && 'run' in state.selected && state.selected.run === entry.databaseId
          }
          onClick={() => void activity.select({ run: entry.databaseId })}
        >
          {icons.run(13)}
          <span className={styles.title}>{title}</span>
          {!!subtitle && <span className={styles.subtitle}>{subtitle}</span>}
          <span className={styles.badge} data-tone={tone}>
            {symbols[tone](11)}
            {status.replaceAll('_', ' ')}
          </span>
          <span className={styles.date}>{date && date.length >= 10 ? date.slice(0, 10) : ''}</span>
        </Row>
      )
    })
  return (
    <>
      <div className={common.toolbar}>
        {search}
        <span className={common.spacer} />
        <Refresh
          disabled={!client}
          aria-label={t('github.refresh')}
          onClick={() => {
            if (valid()) {
              void browser.refresh(browsing)
              void activity.refresh()
            }
          }}
        >
          {icons.refresh(13)}
        </Refresh>
      </div>
      {hint && repository ? (
        <div className={common.empty}>{t(hint)}</div>
      ) : (
        <div ref={scroll} className={styles.scroll}>
          {state.selected && (
            <div className={styles.detail}>
              <div className={styles.detailTitle}>{t('activity.details')}</div>
              <ActivityDetails activity={activity} />
            </div>
          )}
          {section('releases', releases)}
          {section('runs', runs)}
        </div>
      )}
    </>
  )
}

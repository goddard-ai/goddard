import { useSnapshot } from 'onyxia/valtio'
import { toggleGoalGroup, type BossPanels } from './boss-panel-state'
import { bossRequest, type BossTaskHandoff, type WakuClient } from '@waku/client'
import { Input, Menu, VirtualList } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import { useContext, useEffect, useMemo, useState } from 'react'
import { DesktopLanguage, desktopText } from './desktop-language'
import { DesktopSidePanel } from './desktop-side-panel'
import { SurfaceStrip } from './surface-chooser'
import { appearanceIcons } from './appearance-icons'
import { commandIcons } from './command-icons'
import { SenderAvatar } from './message-source'
import { MarkerIcon } from './status-markers'
import { sidebarAge } from './sidebar-age'
import {
  employeeJobIcon,
  goalRows,
  goalAssignments,
  taskHandoffs,
  type GoalRoster,
  type GoalSession,
  type GoalProject,
  type GoalRow,
  type GoalSection,
} from './boss-goals'
import panel from './pasted-text-attachment.style'
import shared from './boss-commits-panel.style'
import search from './archived-settings-page.style'
import styles from './boss-goals-panel.style'
import home from './desktop-home.style'

const Header = createButton(() => styles.header)
const Mode = createButton(() => styles.mode)
const Task = createButton(() => styles.row)
const Employee = createButton(() => styles.assignment)
const More = createButton(() => styles.action)
const Handoff = createButton(() => styles.handoff)

function disclosure(open: boolean) {
  return (
    <svg
      aria-hidden="true"
      width="11"
      height="11"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
    >
      <path d={open ? 'M6 9l6 6 6-6' : 'M9 6l6 6-6 6'} />
    </svg>
  )
}
function marker(status: GoalRow['status']) {
  const icon =
    status === 'cancelled'
      ? 'ban'
      : status === 'failed'
        ? 'x-bold'
        : status === 'finished' || status === 'complete'
          ? 'check'
          : status === 'superseded'
            ? 'rotate-cw'
            : null
  if (icon)
    return (
      <span className={styles.marker} data-tone={status}>
        <MarkerIcon size={12} icon={icon} />
      </span>
    )
  if (['blocked', 'usage_limited', 'budget_limited', 'needs_input', 'attention'].includes(status))
    return (
      <span className={styles.marker} data-tone="warning">
        {appearanceIcons.alert(12)}
      </span>
    )
  if (['starting', 'working', 'finishing'].includes(status))
    return (
      <span className={styles.spinner} data-active={status !== 'finishing'}>
        {appearanceIcons.running(12)}
      </span>
    )
  const path =
    status === 'paused'
      ? 'M8 4v16M16 4v16'
      : status === 'follow_up'
        ? 'M6 8a6 6 0 1 1 12 0c0 7 3 7 3 9H3c0-2 3-2 3-9M10 21h4'
        : status === 'open' || status === 'not_started'
          ? 'M22 12a10 10 0 1 1-20 0 10 10 0 1 1 20 0M13 12a1 1 0 1 1-2 0 1 1 0 1 1 2 0'
          : null
  return (
    <span className={styles.marker} data-tone={status === 'follow_up' ? 'warning' : status}>
      {path ? (
        <svg
          aria-hidden="true"
          width="12"
          height="12"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="2"
        >
          <path d={path} />
        </svg>
      ) : (
        <MarkerIcon icon="hourglass" size={12} />
      )}
    </span>
  )
}

type Item =
  | { key: string; type: 'section'; section: GoalSection; count: number; closed: boolean }
  | { key: string; type: 'task'; row: GoalRow }
  | { key: string; type: 'more'; section: GoalSection; count: number }

export function BossGoalsPanel({
  controls,
  roster,
  client,
  visible,
  tasks,
  projects,
  remote,
  visit,
}: {
  controls: BossPanels['tasks']
  roster: GoalRoster | null
  client: WakuClient | null
  visible: boolean
  tasks: readonly GoalSession[]
  projects: GoalProject[]
  remote: boolean
  visit: (id: string) => void
}) {
  const locale = useContext(DesktopLanguage)
  const { query, filter, handoffs, collapsed, expanded, older } = useSnapshot(controls)
  const [result, setResult] = useState<{
    client: WakuClient
    rows: BossTaskHandoff[]
    failed: boolean
  }>()
  const [now, tick] = useState(() => Math.floor(Date.now() / 1000))
  useEffect(() => {
    if (!visible || !client) return
    let active = true
    let timer: ReturnType<typeof setTimeout> | undefined
    async function update(owner: WakuClient) {
      tick(Math.floor(Date.now() / 1000))
      try {
        const reply = await bossRequest(owner, { type: 'taskHandoffs' })
        if (reply.type !== 'taskHandoffs') throw new Error()
        if (active) setResult({ client: owner, rows: reply.rows, failed: false })
      } catch {
        if (active)
          setResult((last) => ({
            client: owner,
            rows: last?.client === owner ? last.rows : [],
            failed: true,
          }))
      }
      if (active) timer = setTimeout(() => void update(owner), 45000)
    }
    void update(client)
    return () => {
      active = false
      clearTimeout(timer)
    }
  }, [client, visible])
  const current = result?.client === client ? result : undefined
  const project = projects.find((item) => item.id === filter)
  const handoff = useMemo(
    () => taskHandoffs(current?.rows ?? [], query, project?.id),
    [current, query, project?.id],
  )
  const sessions = useMemo(() => new Map(tasks.map((item) => [item.id, item])), [tasks])
  const sections = useMemo(
    () =>
      visible && roster && !handoffs ? goalRows(roster, tasks, projects, now, query, project?.id) : [],
    [visible, roster, handoffs, tasks, projects, now, query, project?.id],
  )
  const searching = !!query.trim()
  const items = useMemo(() => {
    const list: Item[] = []
    for (const { section, rows, recent } of sections) {
      const closed = !searching && collapsed.has(section)
      list.push({ key: section, type: 'section', section, count: rows.length, closed })
      if (closed) continue
      for (const row of searching || older.has(section) ? rows : recent)
        list.push({ key: row.outcome.id, type: 'task', row })
      if (!searching && recent.length < rows.length)
        list.push({ key: 'more:' + section, type: 'more', section, count: rows.length - recent.length })
    }
    return list
  }, [sections, collapsed, older, searching])
  if (!visible) return null
  const prompt = desktopText(locale, 'boss.goals_search')
  const all = desktopText(locale, 'boss.history_all_projects')
  const filtered = searching || !!project
  function label(status: GoalRow['status']) {
    return desktopText(
      locale,
      status === 'history' ? 'boss.goals_history_unavailable' : `boss.goals_status_${status}`,
    )
  }
  function render(item: Item, index: number) {
    if (item.type === 'section') {
      const { section, closed, count } = item
      return (
        <Header
          type="button"
          data-gap={index > 0}
          aria-expanded={!closed}
          onClick={() => toggleGoalGroup(controls, 'collapsed', section)}
          onKeyDown={(event) => {
            if (event.key !== 'ArrowLeft' && event.key !== 'ArrowRight') return
            event.preventDefault()
            event.stopPropagation()
            toggleGoalGroup(controls, 'collapsed', section, event.key === 'ArrowLeft')
          }}
        >
          {desktopText(
            locale,
            section === 'running' ? 'boss.goals_in_progress' : `boss.goals_section_${section}`,
          )}
          {closed && <span>{count}</span>}
          {disclosure(!closed)}
        </Header>
      )
    }
    if (item.type === 'more')
      return (
        <More type="button" onClick={() => toggleGoalGroup(controls, 'older', item.section)}>
          {desktopText(
            locale,
            older.has(item.section) ? 'boss.goals_show_less' : 'boss.goals_show_older',
            { count: item.count },
          )}
        </More>
      )
    const { row } = item
    const { outcome, status } = row
    const title = outcome.outcome.trim() || desktopText(locale, 'boss.goals_untitled')
    const open = expanded.has(item.key)
    const age = sidebarAge(row.updated * 1000, now * 1000, locale)!
    const details = open ? goalAssignments(row, sessions) : []
    return (
      <div>
        <Task
          type="button"
          aria-expanded={open}
          aria-label={desktopText(locale, open ? 'boss.goals_hide_details' : 'boss.goals_show_details', {
            title,
            status: label(status),
          })}
          onClick={() => toggleGoalGroup(controls, 'expanded', item.key)}
          onKeyDown={(event) => {
            if (event.key !== 'ArrowLeft' && event.key !== 'ArrowRight') return
            event.preventDefault()
            event.stopPropagation()
            toggleGoalGroup(controls, 'expanded', item.key, event.key === 'ArrowRight')
          }}
        >
          <span className={styles.title}>
            {marker(status)}
            <span className={styles.text}>{title}</span>
            {disclosure(open)}
          </span>
          <span className={styles.detail}>
            {row.project && (
              <>
                {commandIcons.folder(11)}
                <span className={styles.label}>{row.project}</span>
              </>
            )}
            {row.section !== 'pending' &&
              row.owed > 0 &&
              desktopText(locale, 'boss.goals_handoffs_owed', { count: row.owed })}
            <span className={styles.age}>
              {now - row.updated < 60
                ? age
                : desktopText(locale, 'boss.goals_updated_ago', { ago: age })}
            </span>
          </span>
          {row.queuedExtra > 0 && (
            <span className={styles.detail}>
              {desktopText(locale, 'boss.goals_more_queued', { count: row.queuedExtra })}
            </span>
          )}
        </Task>
        {details.map(({ entry, name, job, status, task, member, unread }) => {
          const identity = entry.identity ?? member?.identity
          const icon = employeeJobIcon(job ?? '', member, roster?.personaIcons)
          const employee =
            name ||
            desktopText(locale, job ? 'boss.goals_unknown_employee' : 'boss.goals_entry_unavailable')
          const suffix = [
            entry.generation > 1 &&
              desktopText(locale, 'boss.goals_entry_attempt', { number: entry.generation }),
            entry.finishesOutcome && desktopText(locale, 'boss.goals_entry_finisher'),
          ]
            .filter(Boolean)
            .join(' · ')
          return (
            <Employee
              key={entry.session + ':' + entry.generation}
              type="button"
              disabled={!task}
              aria-description={
                unread ? desktopText(locale, 'boss.employee_needs_attention') : undefined
              }
              aria-label={desktopText(
                locale,
                task ? 'boss.goals_open_assignment' : 'boss.goals_assignment_status',
                { label: [employee, suffix].filter(Boolean).join(' — '), status: label(status) },
              )}
              onClick={() => {
                if (task) visit(task.id)
              }}
            >
              {identity && <SenderAvatar identity={identity} sidebar />}
              <span className={styles.summary}>
                <span>{employee}</span>
                <span className={styles.job}>
                  {commandIcons[icon](11)} {[job, suffix].filter(Boolean).join(' · ')}
                </span>
              </span>
              {unread && (
                <span
                  className={styles.unread}
                  aria-label={desktopText(locale, 'boss.employee_needs_attention')}
                />
              )}
              {marker(status)}
            </Employee>
          )
        })}
        {open && outcome.completionConflict && (
          <div className={styles.note}>
            {desktopText(locale, 'boss.goals_conflict')} · {outcome.completionConflict.reason}
          </div>
        )}
        {open && !details.length && !outcome.completionConflict && (
          <div className={styles.note}>{desktopText(locale, 'boss.goals_no_assignments')}</div>
        )}
      </div>
    )
  }
  const feedback = current?.failed
    ? 'boss.handoff_unavailable'
    : !current
      ? 'boss.handoff_loading'
      : !handoff.visible.length
        ? filtered
          ? 'boss.handoff_no_matches'
          : 'boss.handoff_empty'
        : null
  return (
    <DesktopSidePanel
      data-boss-goals=""
      surface="goals"
      aria-label={desktopText(locale, 'right_panel.goals')}
      className={panel.panel}
    >
      <SurfaceStrip focusActive />
      <div className={shared.feed}>
        <div className={shared.filters}>
          <div className={search.search}>
            {commandIcons.search(13)}
            <Input
              aria-label={prompt}
              placeholder={prompt}
              value={query}
              onValueChange={(value) => {
                controls.query = value
              }}
              className={search.input}
            />
          </div>
          <Menu.Root>
            <Menu.Trigger className={shared.picker}>
              {commandIcons.folder(12)} {project?.label ?? all}
            </Menu.Trigger>
            <Menu.Popup className={home.taskMenu}>
              <Menu.Item
                className={home.taskMenuItem}
                onClick={() => {
                  controls.filter = undefined
                }}
              >
                {all}
              </Menu.Item>
              {projects.map((item) => (
                <Menu.Item
                  className={home.taskMenuItem}
                  key={item.id}
                  onClick={() => {
                    controls.filter = item.id
                  }}
                >
                  {item.label}
                </Menu.Item>
              ))}
            </Menu.Popup>
          </Menu.Root>
        </div>
        <div className={styles.modes}>
          <Mode
            type="button"
            aria-pressed={!handoffs}
            onClick={() => {
              controls.handoffs = false
            }}
          >
            {desktopText(locale, 'boss.handoff_all_tasks')}
          </Mode>
          <Mode
            type="button"
            aria-pressed={handoffs}
            onClick={() => {
              controls.handoffs = true
            }}
          >
            {desktopText(
              locale,
              current && !current.failed ? 'boss.handoff_filter_count' : 'boss.handoff_filter',
              { count: handoff.count },
            )}
          </Mode>
        </div>
        {handoffs ? (
          <>
            {feedback && (
              <div role="status" className={styles.note}>
                {desktopText(locale, feedback)}
              </div>
            )}
            <VirtualList
              items={handoff.visible}
              itemKey={(item) => item.sessionId}
              estimatedRowHeight={44}
              style={{ flex: 1, minHeight: 0 }}
              renderItem={(row, index) => {
                const elapsed = Math.max(0, now - row.stoppedAt)
                return (
                  <div>
                    {index === handoff.unverified && (
                      <div className={styles.note}>{desktopText(locale, 'boss.handoff_unverified')}</div>
                    )}
                    <Handoff type="button" data-divider={index > 0} onClick={() => visit(row.sessionId)}>
                      <span className={styles.text}>{row.jobTitle}</span>
                      <span className={styles.meta}>
                        {remote ? commandIcons.globe(12) : commandIcons.folder(12)}
                        <span className={styles.text}>
                          {row.projectName}
                          {row.outcome && row.outcome !== row.jobTitle ? ' · ' + row.outcome : ''}
                        </span>
                        {row.stoppedAt > 0 &&
                          (elapsed < 3600
                            ? Math.floor(elapsed / 60) + 'm'
                            : elapsed < 86400
                              ? Math.floor(elapsed / 3600) + 'h'
                              : Math.floor(elapsed / 86400) + 'd')}
                      </span>
                    </Handoff>
                  </div>
                )
              }}
            />
          </>
        ) : (
          <>
            {!client?.connected && (
              <div role="status" className={styles.note}>
                {desktopText(locale, 'boss.goals_offline')}
              </div>
            )}
            {!items.length ? (
              <div role="status" className={shared.feedback}>
                <strong>
                  {desktopText(
                    locale,
                    !roster
                      ? 'boss.goals_loading'
                      : filtered
                        ? 'boss.goals_no_matches'
                        : 'boss.goals_empty_title',
                  )}
                </strong>
                <p>
                  {desktopText(
                    locale,
                    !roster
                      ? 'boss.goals_loading_body'
                      : filtered
                        ? 'boss.goals_no_matches_body'
                        : 'boss.goals_empty_body',
                  )}
                </p>
              </div>
            ) : (
              <VirtualList
                items={items}
                itemKey={(item) => item.key}
                estimatedRowHeight={50}
                style={{ flex: 1, minHeight: 0 }}
                renderItem={render}
              />
            )}
          </>
        )}
      </div>
    </DesktopSidePanel>
  )
}

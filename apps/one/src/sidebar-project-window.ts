import type { AgentSession } from '@waku/client'
import { sidebarOrderRelated, sidebarTaskDormant } from './sidebar-tasks'

type Reveal = { live: number; dormant: number }
export type ProjectReveals = Record<string, Reveal>
const initial = { live: 0, dormant: 0 }
const firstPage = 16

export function revealNextProjectPage(current: ProjectReveals, key: string, kind: keyof Reveal) {
  const previous = current[key] ?? initial
  return { ...current, [key]: { ...previous, [kind]: previous[kind] + 30 } }
}

export function sidebarProjectWindow(
  tasks: readonly AgentSession[],
  now: number,
  days: number | null,
  related: boolean,
  reveal: Reveal = initial,
) {
  const active: AgentSession[] = []
  const dormant: AgentSession[] = []
  for (const task of tasks) {
    if (task.pinned_at != null) continue
    if (sidebarTaskDormant(task, now, days)) dormant.push(task)
    else active.push(task)
  }
  const live = sidebarOrderRelated(active, related)
  const limit = firstPage + reveal.live
  // Live families stay together before paging. Dormant reveals count the
  // newest tasks first, then group only the part the user has asked to see.
  const shown = [
    ...live.slice(0, limit),
    ...sidebarOrderRelated(dormant.slice(0, reveal.dormant), related),
  ]
  const next = live.length > limit ? 'live' : dormant.length > reveal.dormant ? 'dormant' : null
  return {
    tasks: shown,
    next,
    revealSelection(current: ProjectReveals, key: string, id: string) {
      const index = live.findIndex((task) => task.id === id)
      const field = index < 0 ? 'dormant' : 'live'
      const needed =
        index < 0 ? dormant.findIndex((task) => task.id === id) + 1 : index + 1 - firstPage
      const previous = current[key] ?? initial
      if (needed <= previous[field]) return current
      return { ...current, [key]: { ...previous, [field]: needed } }
    },
  } as const
}

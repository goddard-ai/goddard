import type { EvalUsageStats, EvalUsageTotals } from '@waku/client'
import { desktopText, type DesktopLocale } from './desktop-language'

const features = {
  evaluate: ['routing.feature_evaluate', 'routing.feature_evaluate_description'],
  'turn-status': ['routing.feature_turn_status', 'routing.feature_turn_status_description'],
  'title-quality': ['routing.feature_title_quality', 'routing.feature_title_quality_description'],
  route: ['routing.feature_route', 'routing.feature_route_description'],
  'route-effort': ['routing.feature_route_effort', 'routing.feature_route_effort_description'],
  'route-phase': ['routing.feature_route_phase', 'routing.feature_route_phase_description'],
  'route-handoff': ['routing.feature_route_handoff', 'routing.feature_route_handoff_description'],
  'route-class-suggest': [
    'routing.feature_route_class_suggest',
    'routing.feature_route_class_suggest_description',
  ],
  'next-action': ['jev.suggested_actions_title', 'routing.feature_next_action_description'],
  'inbox-action': ['routing.feature_inbox_action', 'routing.feature_inbox_action_description'],
  'paste-classification': [
    'routing.feature_paste_classification',
    'routing.feature_paste_classification_description',
  ],
  'provider-switch': [
    'routing.feature_provider_switch',
    'routing.feature_provider_switch_description',
  ],
  'memory-rank': ['routing.feature_memory_rank', 'routing.feature_memory_rank_description'],
  'memory-triage': ['routing.feature_memory_triage', 'routing.feature_memory_triage_description'],
  'project-map': ['routing.feature_project_map', 'routing.feature_project_map_description'],
  'permission-review': [
    'routing.feature_permission_review',
    'routing.feature_permission_review_description',
  ],
  'auto-prompt': ['auto_prompts.title', 'routing.feature_auto_prompt_description'],
  'auto-prompt-suggest': [
    'auto_prompts.suggest',
    'routing.feature_auto_prompt_suggest_description',
  ],
  'auto-prompt-preview': [
    'auto_prompts.try_task',
    'routing.feature_auto_prompt_preview_description',
  ],
  'managed-goal': ['routing.feature_managed_goal', 'routing.feature_managed_goal_description'],
  'computer-use': ['routing.feature_computer_use', 'routing.feature_computer_use_description'],
  'voice-briefing-gate': [
    'routing.feature_voice_briefing_gate',
    'routing.feature_voice_briefing_gate_description',
  ],
  'boss-speech': ['routing.feature_boss_speech', 'routing.feature_boss_speech_description'],
  'boss-context-router': [
    'routing.feature_boss_context_router',
    'routing.feature_boss_context_router_description',
  ],
  'boss-instruction-pins': ['boss.pinned_instructions', 'boss.instruction_capture_description'],
} as const

export function compactTokens(count: number) {
  const unit = (
    [
      [1e12, 'T'],
      [1e9, 'B'],
      [1e6, 'M'],
      [1e3, 'K'],
    ] as const
  ).find(([size]) => count >= size)
  if (!unit) return String(Math.max(0, Math.round(count)))
  const scaled = count / unit[0]
  const digits = scaled >= 100 ? 0 : scaled >= 10 ? 1 : 2
  // Rust's decimal formatter rounds exact halves to even.
  const factor = 10 ** digits
  const atPrecision = scaled * factor
  const exactHalf = Number.isInteger(scaled * 2 ** (digits + 1)) && atPrecision % 1 === 0.5
  const rounded =
    exactHalf && Math.floor(atPrecision) % 2 === 0 ? Math.floor(atPrecision) / factor : scaled
  return rounded.toFixed(digits).replace(/\.0+$/, '') + unit[1]
}

export function matchesJev(query: string, ...text: string[]) {
  const words = text.join(' ').toLowerCase()
  return query
    .trim()
    .toLowerCase()
    .split(/\s+/)
    .every((token) => words.includes(token))
}

function featureText(locale: DesktopLocale, tag: string) {
  if (tag === 'memory-place')
    return [
      'Memory placement (shadow)',
      'Placement suggestions for newly inserted memory facts.',
    ] as const
  if (tag === 'memory-surface')
    return [
      'Memory surfacing (shadow)',
      'Relevance judgments for authorized memory cues on each prompt.',
    ] as const
  if (!Object.hasOwn(features, tag)) return [tag, ''] as const
  const [label, description] = features[tag as keyof typeof features]
  return [desktopText(locale, label), desktopText(locale, description)] as const
}

export function usageRows(locale: DesktopLocale, stats: EvalUsageStats | undefined, query: string) {
  const rows: {
    key: string
    title: string
    description: string
    calls?: string
    tokens: string
  }[] = []
  if (!stats?.totals.calls) return rows
  const tokens = (item: EvalUsageTotals) =>
    desktopText(locale, 'routing.usage_tokens', {
      input: compactTokens(item.inputTokens),
      output: compactTokens(item.outputTokens),
    })
  const { calls, callsWithUsage } = stats.totals
  const untracked = calls - callsWithUsage
  const total = desktopText(locale, 'routing.usage_total')
  const group = desktopText(locale, 'jev.tab_usage')
  const description = desktopText(
    locale,
    untracked > 0 ? 'routing.usage_total_description_untracked' : 'routing.usage_total_description',
    { calls, untracked },
  )
  if (matchesJev(query, group, total, description))
    rows.push({ key: 'total', title: total, description, tokens: tokens(stats.totals) })
  for (const tag of Object.keys(stats.features).sort()) {
    const item = stats.features[tag]!
    const [title, detail] = featureText(locale, tag)
    const count = desktopText(locale, 'routing.usage_feature_calls', { calls: item.calls })
    if (matchesJev(query, group, tag, title, detail || count))
      rows.push({
        key: 'feature:' + tag,
        title,
        description: detail || count,
        calls: detail ? count : undefined,
        tokens: tokens(item),
      })
  }
  return rows
}

import type { AgentSession } from '@waku/client'

function tokens(n: number) {
  if (n >= 999500) return (n / 1000000).toFixed(1) + 'M'
  if (n >= 1000) return (n / 1000).toFixed(1) + 'k'
  return String(n)
}

export function contextDisplay(usage: AgentSession['context_usage']) {
  const count = usage?.tokens ?? 0
  const size = usage?.window
  if (!size || size <= 0) return { percent: null, value: tokens(count) }
  const percent = Math.min(100, (count * 100) / size)
  return {
    percent,
    value: `${tokens(Math.min(count, size))} / ${tokens(size)} (${percent.toFixed(0)}%)`,
  }
}

export function meterColor(percent: number) {
  return percent >= 95 ? 'var(--diff-remove)' : percent >= 80 ? 'var(--warning)' : 'var(--info)'
}

export function ringPath(percent: number | null) {
  if (percent == null) return ''
  const fraction = Math.max(0.05, percent / 100)
  if (fraction >= 0.999) return 'M6.5 1.25 A5.25 5.25 0 1 1 6.5 11.75 A5.25 5.25 0 1 1 6.5 1.25'
  const angle = fraction * Math.PI * 2
  return `M6.5 1.25 A5.25 5.25 0 ${fraction > 0.5 ? 1 : 0} 1 ${6.5 + Math.sin(angle) * 5.25} ${6.5 - Math.cos(angle) * 5.25}`
}

export function usageShortcut(event: KeyboardEvent) {
  return (
    event.metaKey &&
    !event.altKey &&
    !event.ctrlKey &&
    !event.shiftKey &&
    !event.repeat &&
    !event.isComposing &&
    !event.defaultPrevented &&
    event.key.toLowerCase() === 'u'
  )
}

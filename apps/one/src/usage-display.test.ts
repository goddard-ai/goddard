import { expect, test } from 'bun:test'
import type { WakuClient, PlanUsage } from '@waku/client'
import { usageShortcuts } from './file-shortcuts'
import { contextDisplay, meterColor, ringPath } from './usage-display'
import { creditSummary, planMeter, resetLabel } from './plan-usage'

test('context figures distinguish unknown windows, measured zero, and overflow', () => {
  expect(contextDisplay(null)).toEqual({ percent: null, value: '0' })
  expect(contextDisplay({ tokens: 1200, window: null })).toEqual({ percent: null, value: '1.2k' })
  expect(contextDisplay({ tokens: 0, window: 500 })).toEqual({ percent: 0, value: '0 / 500 (0%)' })
  expect(contextDisplay({ tokens: 1000001, window: 999500 })).toEqual({
    percent: 100,
    value: '1.0M / 1.0M (100%)',
  })
  expect(ringPath(null)).toBe('')
  expect(ringPath(0)).toBe(ringPath(5))
  expect(ringPath(100).match(/A/g)).toHaveLength(2)
  expect([79, 80, 95].map(meterColor)).toEqual([
    'var(--info)',
    'var(--warning)',
    'var(--diff-remove)',
  ])
})
test('usage shortcut leaves mark unread, composition and repeated keydowns alone', () => {
  const usageShortcut = (event: KeyboardEvent) => usageShortcuts().match(event) === 'usage'
  const key = {
    metaKey: true,
    key: 'u',
    ctrlKey: false,
    altKey: false,
    shiftKey: false,
  } as KeyboardEvent
  expect(usageShortcut(key)).toBe(true)
  for (const other of [
    'altKey',
    'shiftKey',
    'ctrlKey',
    'repeat',
    'isComposing',
    'defaultPrevented',
  ])
    expect(usageShortcut({ ...key, [other]: true } as KeyboardEvent)).toBe(false)
})
test('reset countdown rounds up to minutes, then switches to local time', () => {
  expect([0, 1, 3541, 3601].map((t) => resetLabel(t, 0))).toEqual([
    'Resets soon',
    'Resets in 1 min',
    'Resets in 1 hr',
    'Resets in 1 hr 1 min',
  ])
  expect(resetLabel(new Date(2026, 0, 1, 13, 45).getTime() / 1000, 0)).toBe('Resets Thu 1:45 PM')
})
const usage: PlanUsage = {
  planLabel: 'Pro',
  windows: [{ label: 'Weekly', percent: 80, resetsAt: null }],
  resetCredits: { availableCount: 2, nextExpiresAt: null },
}
test('one refresh per provider and connection keeps live windows when a slower fetch returns credits', async () => {
  const requests: unknown[] = []
  const client = {
    connected: true,
    request: async (command: { type: string }) => {
      requests.push(command)
      return command.type === 'getSettings'
        ? { type: 'settings', settings: { provider_binary_overrides: { codex: 'custom' } } }
        : { type: 'planUsage', usage }
    },
  } as unknown as WakuClient
  const meter = planMeter(client, 'codex')
  const first = meter.refresh()
  await planMeter(client, 'codex').refresh()
  meter.receive({ planLabel: 'Pro', windows: [] })
  await first
  meter.invalidate()
  await meter.refresh()
  expect(requests).toEqual([
    { type: 'getSettings' },
    { type: 'fetchPlanUsage', provider: 'codex', binaryOverride: 'custom', cliVersion: null },
  ])
  expect(meter.state.usage).toEqual({ ...usage, windows: [] })
  meter.receive({ ...usage, resetCredits: null })
  expect(meter.state.usage?.resetCredits).toEqual(usage.resetCredits)
  expect(planMeter(client, 'claude').state.usage).toBeNull()
  expect(planMeter({ ...client } as WakuClient, 'codex').state.usage).toBeNull()
})
test('failed refresh leaves cached limits visible and backs off even on reopen', async () => {
  let attempts = 0
  const client = {
    connected: true,
    request: async () => {
      attempts++
      throw new Error('offline')
    },
  } as unknown as WakuClient
  const meter = planMeter(client, 'codex')
  meter.receive(usage)
  await meter.refresh()
  meter.invalidate()
  await meter.refresh()
  await planMeter(client, 'pi').refresh()
  expect(attempts).toBe(1)
  expect(meter.state.usage).toEqual(usage)
  expect(meter.state.error).toBe('offline')
})

test('only a funded Codex meter can redeem, once per confirmation, preserving the returned balance', async () => {
  const commands: { type: string; redeemRequestId: string }[] = []
  const client = {
    connected: true,
    request: async (command: (typeof commands)[number]) => {
      commands.push(command)
      return {
        type: 'codexResetCredit',
        outcome: 'reset',
        usage: { ...usage, resetCredits: null, windows: [] },
      }
    },
  } as unknown as WakuClient
  const meter = planMeter(client, 'codex')
  const other = planMeter(client, 'claude')
  other.receive(usage)
  await other.redeem()
  await meter.redeem()
  expect(commands).toHaveLength(0)
  meter.receive(usage)
  const result = meter.redeem()
  expect(meter.state.redeeming).toBe(true)
  expect(await meter.redeem()).toBeUndefined()
  expect(await result).toBe('Reset applied — your limits are cleared')
  expect(commands).toEqual([
    { type: 'consumeCodexResetCredit', redeemRequestId: expect.any(String) },
  ])
  expect(meter.state.usage?.resetCredits).toBeNull()
  expect(meter.state.usage?.windows).toEqual([])
  expect(meter.state.redeeming).toBe(false)
  expect(creditSummary(1, null)).toBe('1 reset credit banked')
  expect(creditSummary(2, new Date(2027, 0, 2).getTime() / 1000)).toBe(
    '2 reset credits banked · expires Jan 2',
  )
})
test('an uncertain reset never repeats automatically or revives spent credits from a stale fetch', async () => {
  let release!: () => void
  let attempts = 0
  const client = {
    connected: true,
    request: async (command: { type: string }) => {
      if (command.type === 'getSettings') return { type: 'settings', settings: {} }
      if (command.type === 'fetchPlanUsage') {
        await new Promise<void>((resolve) => {
          release = resolve
        })
        return { type: 'planUsage', usage }
      }
      attempts++
      throw new Error('disconnected')
    },
  } as unknown as WakuClient
  const meter = planMeter(client, 'codex')
  meter.receive(usage)
  const refresh = meter.refresh()
  await Promise.resolve()
  expect(await meter.redeem()).toContain('disconnected')
  release()
  await refresh
  expect(meter.state.usage?.resetCredits).toBeNull()
  await meter.redeem()
  expect(attempts).toBe(1)
})

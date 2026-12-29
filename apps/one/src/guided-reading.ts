import { proxy } from 'onyxia/valtio'

export const tuning = {
  fixation: { min: 1, max: 5, step: 1, initial: 3 },
  saccade: { min: 10, max: 50, step: 10, initial: 10 },
  opacity: { min: 0, max: 100, step: 1, initial: 100 },
}
export type Dial = keyof typeof tuning
export const dials = Object.keys(tuning) as Dial[]

function normalize(field: Dial, value: unknown) {
  const { min, max, step, initial } = tuning[field]
  return typeof value === 'number' && Number.isFinite(value)
    ? Math.max(min, Math.min(max, Math.round(value / step) * step))
    : initial
}

export function importedGuidedReading(settings: object) {
  const raw = settings as Record<string, unknown>
  return {
    enabled: raw.guided_reading_enabled === true,
    fixation: normalize('fixation', raw.guided_reading_fixation),
    saccade: normalize('saccade', raw.guided_reading_saccade),
    opacity: normalize('opacity', raw.guided_reading_opacity),
  }
}

export const guidedReading = proxy(importedGuidedReading({}))
type Preferences = ReturnType<typeof importedGuidedReading>
function key(owner: string, field: keyof Preferences) {
  return JSON.stringify(['goddard.one.guided-reading.v1', owner, field])
}

export function restoreGuidedReading(
  owner: string,
  base: Preferences,
  storage: Pick<Storage, 'getItem'>,
) {
  const next = { ...base }
  for (const field of ['enabled', ...dials] as const) {
    try {
      const value = storage.getItem(key(owner, field))
      if (value === null) continue
      if (field === 'enabled') {
        if (value === 'true' || value === 'false') next.enabled = value === 'true'
      } else if (/^\d+$/.test(value)) next[field] = normalize(field, Number(value))
    } catch {}
  }
  Object.assign(guidedReading, next)
}

export function saveGuidedReading(
  owner: string,
  field: keyof Preferences,
  value: string,
  storage: Pick<Storage, 'setItem'>,
) {
  const next = field === 'enabled' ? value === 'true' : normalize(field, Number(value))
  storage.setItem(key(owner, field), String(next))
  Object.assign(guidedReading, { [field]: next })
}

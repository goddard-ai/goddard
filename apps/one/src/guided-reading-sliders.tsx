import { useContext, useState } from 'react'
import { Slider } from 'onyxia/controls'
import { useSnapshot } from 'onyxia/valtio'
import { DesktopLanguage, desktopText } from './desktop-language'
import { dials, guidedReading, tuning, type Dial } from './guided-reading'
import slider from './notification-settings-group.style'
import styles from './guided-reading-sliders.style'

export function GuidedReadingSliders({ commit }: { commit(field: Dial, value: string): void }) {
  const locale = useContext(DesktopLanguage)
  const saved = useSnapshot(guidedReading)
  const [draft, setDraft] = useState<{ field: Dial; value: number } | null>(null)
  return (
    <div className={styles.tuning}>
      {dials.map((field) => {
        const { min, max, step } = tuning[field]
        const shown = draft?.field === field ? draft.value : saved[field]
        const label = desktopText(locale, `settings.guided_reading_${field}`)
        const format = (v: number) => String(v) + (field === 'opacity' ? '%' : '')
        function finish(v: number) {
          setDraft(null)
          if (saved[field] !== v) commit(field, String(v))
        }
        return (
          <div key={field} className={styles.row}>
            <span className={styles.label}>{label}</span>
            <div
              className={styles.slider}
              onPointerCancel={() => setDraft(null)}
              onKeyDownCapture={(event) => {
                if (event.metaKey || event.ctrlKey || event.altKey) return
                const keys: Record<string, number> = {
                  ArrowLeft: shown - step,
                  ArrowDown: shown - step,
                  ArrowUp: shown + step,
                  ArrowRight: shown + step,
                  Home: min,
                  End: max,
                }
                if (!Object.hasOwn(keys, event.key)) return
                event.preventDefault()
                event.stopPropagation()
                finish(Math.max(min, Math.min(max, keys[event.key]!)))
              }}
            >
              <Slider<number>
                aria-label={label}
                showValue={false}
                min={min}
                max={max}
                step={step}
                format={format}
                classNames={{
                  control: slider.control,
                  track: slider.track,
                  fill: slider.fill,
                  thumb: slider.thumb,
                }}
                value={shown}
                onValueChange={(value) => setDraft({ field, value })}
                onValueCommit={finish}
              />
            </div>
            <span className={styles.value}>{format(shown)}</span>
          </div>
        )
      })}
    </div>
  )
}

import { useRef, useState, type ReactNode } from 'react'
import { Input, Menu, TextArea } from 'one/ui'
import { desktopText, type DesktopLocale } from './desktop-language'
import { speechGateway } from './speech-gateway'
import {
  changeVoiceProvider,
  defaultInstructions,
  phononVoices,
  sleepKey,
  sleepMinute,
  sleepTime,
  summaryModels,
  supportedVoiceModels,
  updateVoice,
  voiceKey,
  voiceModels,
  type VoiceBriefingSettings,
} from './voice-briefing-settings'
import { Volume } from './notification-settings-group'
import { inferenceProviders } from './inference-settings'
import { PickerIcon } from './picker-icon'
import { appearanceIcons } from './appearance-icons'
import menu from './workspace-menu.style'
import options from './notification-settings-group.style'
import card from './daemon-settings-page.style'
import styles from './voice-briefing-tuning.style'

type Sleep = NonNullable<VoiceBriefingSettings['voice_briefing_sleep_window']>
const endpoints = ['start_minute', 'end_minute'] as const
// Start and end have identities even when they cross midnight. An ordered
// range slider would turn the default 22:00–07:00 into daytime quiet hours.
function SleepWindow({
  locale,
  value,
  save,
}: {
  locale: DesktopLocale
  value: Sleep
  save(next: Sleep): void
}) {
  const drag = useRef<{ pointer: number; endpoint: keyof Sleep } | null>(null)
  const [draft, setDraft] = useState<Sleep | null>(null)
  const shown = draft ?? value
  const start = shown.start_minute,
    end = shown.end_minute
  const range = desktopText(locale, 'experiments.voice_briefing_sleep_range', {
    start: sleepTime(start),
    end: sleepTime(end),
  })
  function minute(node: HTMLElement, x: number) {
    const bounds = node.getBoundingClientRect()
    return sleepMinute(((x - bounds.left) * 1440) / Math.max(1, bounds.width))
  }
  return (
    <div className={styles.stack}>
      <div
        className={styles.slider}
        onPointerDown={(event) => {
          if (event.button !== 0) return
          const m = minute(event.currentTarget, event.clientX)
          const endpoint =
            Math.abs(start - m) < Math.abs(end - m) || (start === end && m < start)
              ? 'start_minute'
              : 'end_minute'
          drag.current = { pointer: event.pointerId, endpoint }
          event.currentTarget.setPointerCapture(event.pointerId)
          setDraft({ ...value, [endpoint]: m })
        }}
        onPointerMove={(event) => {
          if (drag.current?.pointer === event.pointerId)
            setDraft({
              ...value,
              [drag.current.endpoint]: minute(event.currentTarget, event.clientX),
            })
        }}
        onPointerCancel={() => {
          drag.current = null
          setDraft(null)
        }}
        onPointerUp={(event) => {
          if (drag.current?.pointer !== event.pointerId) return
          save({ ...value, [drag.current.endpoint]: minute(event.currentTarget, event.clientX) })
          drag.current = null
          setDraft(null)
        }}
      >
        <div className={styles.track} />
        {(start <= end ? [[start, end] as const] : [[0, end] as const, [start, 1440] as const]).map(
          ([a, b], i) => (
            <div
              key={i}
              className={styles.fill}
              style={{ left: a / 14.4 + '%', width: (b - a) / 14.4 + '%' }}
            />
          ),
        )}
        {endpoints.map((key, i) => (
          <button
            key={key}
            type="button"
            className={styles.thumb}
            role="slider"
            aria-label={range.split('·')[i]?.trim() ?? range}
            aria-valuetext={sleepTime(shown[key])}
            aria-valuenow={shown[key]}
            aria-valuemin={0}
            aria-valuemax={1440}
            style={{ left: shown[key] / 14.4 + '%' }}
            onKeyDown={(event) => {
              const next = sleepKey(value[key], event.key)
              if (next === undefined) return
              event.preventDefault()
              save({ ...value, [key]: sleepMinute(next) })
            }}
          />
        ))}
      </div>
      <span>{range}</span>
    </div>
  )
}

function Choice<K extends string>({
  label,
  value,
  labels,
  keys,
  change,
  narrow,
}: {
  label: string
  value: string
  labels: Record<K, string>
  keys: K[]
  change(value: K): void
  narrow?: boolean
}) {
  return (
    <Menu.Root>
      <Menu.Trigger className={styles.select} data-narrow={narrow} aria-label={label}>
        {labels[value as K]}
        <svg
          width="12"
          height="12"
          viewBox="0 0 24 24"
          stroke="currentColor"
          strokeWidth="2"
          fill="none"
          aria-hidden="true"
        >
          <path d="m6 9 6 6 6-6" />
        </svg>
      </Menu.Trigger>
      <Menu.Popup align="end" className={menu.menu}>
        {keys.map((key) => (
          <Menu.Item key={key} className={options.option} onClick={() => change(key)}>
            {labels[key]}
            {key === value && <PickerIcon icon="check" />}
          </Menu.Item>
        ))}
      </Menu.Popup>
    </Menu.Root>
  )
}
function Row({ label, children, multi }: { label: string; children: ReactNode; multi?: boolean }) {
  return (
    <div className={styles.row} data-multi={multi}>
      <span className={styles.label}>{label}</span>
      {children}
    </div>
  )
}
function Toggle({
  label,
  enabled,
  change,
  disabled,
}: {
  label: string
  enabled: boolean
  change(value: boolean): void
  disabled?: boolean
}) {
  return (
    <Row label={label}>
      <button
        type="button"
        role="switch"
        aria-label={label}
        aria-checked={enabled}
        disabled={disabled}
        className={enabled ? card.on : card.off}
        onClick={() => change(!enabled)}
      >
        <span className={card.thumb} />
      </button>
    </Row>
  )
}

export function VoiceBriefingTuning({
  locale,
  settings: s,
  save,
  providerReady,
  evalReady,
}: {
  locale: DesktopLocale
  settings: VoiceBriefingSettings
  save(next: VoiceBriefingSettings): void
  providerReady: boolean
  evalReady: boolean
}) {
  type Name = Parameters<typeof desktopText>[1] extends infer K
    ? K extends `experiments.voice_briefing_${infer N}`
      ? N
      : never
    : never
  const t = (name: Name) => desktopText(locale, `experiments.voice_briefing_${name}`)
  const change = (patch: Partial<VoiceBriefingSettings>) => save({ ...s, ...patch })
  const provider = s.voice_briefing_provider,
    model = s.voice_briefing_tts_model
  const key = voiceKey(model)
  const sleep = s.voice_briefing_sleep_window
  const [draft, setDraft] = useState<{ key: string; value: string } | null>(null)
  const warning = (message: string) => (
    <div className={styles.warning}>
      {appearanceIcons.alert(12)}
      {message}
    </div>
  )
  return (
    <div className={styles.group}>
      <div>{t('caption')}</div>
      <Row label={t('provider')}>
        <Choice
          label={t('provider')}
          value={provider}
          keys={['vercelGateway', 'openRouter']}
          labels={{
            vercelGateway: inferenceProviders.vercelGateway.name,
            openRouter: inferenceProviders.openRouter.name,
          }}
          change={(next) => save(changeVoiceProvider(s, next))}
        />
      </Row>
      {!providerReady && warning(t('needs_key'))}
      <Row label={t('model')}>
        <Choice
          label={t('model')}
          value={s.voice_briefing_summary_custom ? 'custom' : s.voice_briefing_summary_model}
          labels={summaryModels}
          keys={Object.keys(summaryModels) as (keyof typeof summaryModels)[]}
          change={(next) =>
            change({
              voice_briefing_summary_custom: next === 'custom',
              voice_briefing_summary_model: next === 'custom' ? '' : next,
            })
          }
        />
      </Row>
      {s.voice_briefing_summary_custom && (
        <Row label={t('custom_model')}>
          <Input
            aria-label={t('custom_model')}
            className={styles.input}
            placeholder={t('model_placeholder')}
            value={s.voice_briefing_summary_model}
            onValueChange={(value) => change({ voice_briefing_summary_model: value })}
          />
        </Row>
      )}
      <Row label={t('tts')}>
        <Choice
          narrow
          label={t('tts')}
          value={model}
          labels={voiceModels}
          keys={supportedVoiceModels(provider)}
          change={(next) => change({ voice_briefing_tts_model: next })}
        />
      </Row>
      {model === 'custom' && (
        <Row label={t('custom_model')}>
          <Input
            aria-label={t('tts') + ' ' + t('custom_model')}
            className={styles.input}
            placeholder={t('custom_model_placeholder')}
            value={s.voice_briefing_tts_custom_model}
            onValueChange={(value) => change({ voice_briefing_tts_custom_model: value })}
          />
        </Row>
      )}
      {model === 'phonon' ? (
        <>
          <Row label={t('phonon_voice')}>
            <Choice
              label={t('phonon_voice')}
              value={s.voice_briefing_phonon_voice}
              labels={phononVoices}
              keys={Object.keys(phononVoices) as (keyof typeof phononVoices)[]}
              change={(voice) => change({ voice_briefing_phonon_voice: voice })}
            />
          </Row>
          <div>{t('phonon_caption')}</div>
        </>
      ) : (
        <>
          <Row label={t('tts_voice')}>
            <Input
              key={key}
              className={styles.input}
              aria-label={t('tts_voice')}
              placeholder={t('tts_voice_placeholder')}
              value={draft?.key === key ? draft.value : (s.voice_briefing_tts_voices[key] ?? '')}
              onValueChange={(value) => {
                setDraft({ key, value })
                save(updateVoice(s, value))
              }}
              onBlur={() => setDraft(null)}
            />
          </Row>
          <div>
            {desktopText(locale, 'experiments.voice_briefing_tts_voice_caption', {
              voice: speechGateway(s)?.voice ?? 'Kore',
            })}
          </div>
        </>
      )}
      <Row label={t('volume')}>
        <Volume
          wide
          label={t('volume')}
          value={s.voice_briefing_volume}
          commit={(volume) => change({ voice_briefing_volume: volume })}
        />
      </Row>
      <Row multi label={t('instructions')}>
        <div className={styles.stack}>
          <TextArea
            className={styles.multi}
            aria-label={t('instructions')}
            placeholder={t('instructions_placeholder')}
            value={s.voice_briefing_summary_instructions}
            onValueChange={(value) => change({ voice_briefing_summary_instructions: value })}
          />
          <button
            type="button"
            className={styles.button}
            disabled={s.voice_briefing_summary_instructions === defaultInstructions}
            onClick={() => change({ voice_briefing_summary_instructions: defaultInstructions })}
          >
            {t('reset_instructions')}
          </button>
        </div>
      </Row>
      <Toggle
        label={t('autoplay')}
        enabled={s.voice_briefing_autoplay}
        change={(value) => change({ voice_briefing_autoplay: value })}
      />
      <Toggle
        label={t('eager')}
        enabled={s.voice_briefing_eager}
        disabled={!s.voice_briefing_autoplay}
        change={(value) => change({ voice_briefing_eager: value })}
      />
      <div>{t('eager_caption')}</div>
      {s.voice_briefing_autoplay && (
        <>
          <Toggle
            label={t('dnd')}
            enabled={!!sleep}
            change={(value) =>
              change({
                voice_briefing_sleep_window: value ? { start_minute: 1320, end_minute: 420 } : null,
              })
            }
          />
          {sleep && (
            <>
              <Row label={t('sleep_window')}>
                <SleepWindow
                  locale={locale}
                  value={sleep}
                  save={(value) => change({ voice_briefing_sleep_window: value })}
                />
              </Row>
              <div>{t('dnd_caption')}</div>
            </>
          )}
        </>
      )}
      <Toggle
        label={t('gate')}
        enabled={s.voice_briefing_gate_enabled}
        change={(value) => change({ voice_briefing_gate_enabled: value })}
      />
      {s.voice_briefing_gate_enabled && (
        <>
          <Row multi label={t('gate_instructions')}>
            <TextArea
              className={styles.multi}
              aria-label={t('gate_instructions')}
              placeholder={t('gate_placeholder')}
              value={s.voice_briefing_gate_instructions}
              onValueChange={(value) => change({ voice_briefing_gate_instructions: value })}
            />
          </Row>
          <div>{t('gate_examples')}</div>
          {(['gate_example_decision', 'gate_example_blockers', 'gate_example_risks'] as const).map(
            (name) => (
              <button
                type="button"
                key={name}
                className={styles.button}
                onClick={() =>
                  change({
                    voice_briefing_gate_instructions: [
                      s.voice_briefing_gate_instructions.trimEnd(),
                      t(name),
                    ]
                      .filter(Boolean)
                      .join('\n'),
                  })
                }
              >
                {t(name)}
              </button>
            ),
          )}
          {!evalReady && warning(t('gate_needs_eval'))}
        </>
      )}
    </div>
  )
}

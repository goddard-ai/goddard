import { SettingTitle } from './setting-title'
import { Fragment, useContext, useEffect, useState } from 'react'
import { Menu } from 'one/ui'
import { Slider } from 'onyxia/controls'
import { createButton } from 'onyxia/pandacss'
import { DesktopLanguage, desktopText } from './desktop-language'
import { PickerIcon } from './picker-icon'
import { playCompletionSound } from './completion-sound.macos'
import type { TaskNotificationPreferences } from './task-notification-observer'
import {
  completionSounds,
  soundLabel,
  volumeKey,
  type NotificationEdit,
  type notificationCards,
} from './notification-settings'
import menu from './workspace-menu.style'
import page from './daemon-settings-page.style'
import styles from './notification-settings-group.style'

const Retry = createButton(() => page.retry)

function preview(sound: string, volume: number) {
  void playCompletionSound(sound, volume).catch(() => {})
}

function SoundOption({
  sound,
  volume,
  active,
  selected,
}: {
  sound: string
  volume: number
  active: boolean
  selected: boolean
}) {
  useEffect(() => {
    if (active) preview(sound, volume)
  }, [active, sound, volume])
  return (
    <>
      {soundLabel(sound)}
      {selected && <PickerIcon icon="check" size={12} />}
    </>
  )
}

export function Volume({
  wide = false,
  value,
  label,
  commit,
}: {
  value: number
  label: string
  wide?: boolean
  commit(value: number): void
}) {
  const [draft, setDraft] = useState<number | null>(null)
  const shown = draft ?? value
  return (
    <>
      <div
        className={wide ? styles.wideVolume : styles.volume}
        onPointerCancel={() => setDraft(null)}
        onKeyDownCapture={(event) => {
          const next = volumeKey(shown, event.key)
          if (next === undefined || event.metaKey || event.altKey || event.ctrlKey) return
          event.preventDefault()
          event.stopPropagation()
          setDraft(null)
          if (next !== value) commit(next)
        }}
      >
        <Slider<number>
          aria-label={label}
          showValue={false}
          min={0}
          max={2}
          step={0.01}
          format={(v) => Math.round(v * 100) + '%'}
          classNames={{
            control: styles.control,
            track: styles.track,
            fill: styles.fill,
            thumb: styles.thumb,
          }}
          value={shown}
          onValueChange={(v) => setDraft(v)}
          onValueCommit={(v) => {
            setDraft(null)
            if (v !== value) commit(v)
          }}
        />
      </div>
      <span className={styles.percent}>{Math.round(shown * 100)}%</span>
    </>
  )
}

export function NotificationSettingsGroup({
  cards,
  preferences,
  change,
}: {
  cards: ReturnType<typeof notificationCards>
  preferences: TaskNotificationPreferences
  change(edit: NotificationEdit): boolean
}) {
  const locale = useContext(DesktopLanguage)
  const [failed, setFailed] = useState<
    Partial<Record<NotificationEdit['field'], NotificationEdit>>
  >({})
  function apply(edit: NotificationEdit) {
    const saved = change(edit)
    setFailed((previous) => ({ ...previous, [edit.field]: saved ? undefined : edit }))
    if (!saved) return
    if (edit.field === 'completionSound') preview(edit.value, preferences.completionSoundVolume)
    if (edit.field === 'completionSoundVolume') preview(preferences.completionSound, edit.value)
  }
  function control(field: NotificationEdit['field'], label: string) {
    if (field === 'completionSoundVolume')
      return (
        <Volume
          label={label}
          value={preferences[field]}
          commit={(value) => apply({ field, value })}
        />
      )
    if (field === 'completionSound')
      return (
        <Menu.Root>
          <Menu.Trigger className={styles.selector} aria-label={label}>
            {soundLabel(preferences[field])}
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
            {completionSounds.map((sound) => (
              <Menu.Item
                key={sound}
                label={soundLabel(sound)}
                className={styles.option}
                onClick={() => apply({ field, value: sound })}
                render={(props, state) => (
                  <div {...props}>
                    <SoundOption
                      active={state.highlighted}
                      sound={sound}
                      volume={preferences.completionSoundVolume}
                      selected={preferences[field] === sound}
                    />
                  </div>
                )}
              />
            ))}
          </Menu.Popup>
        </Menu.Root>
      )
    const enabled = preferences[field]
    return (
      <button
        type="button"
        className={enabled ? page.on : page.off}
        role="switch"
        aria-label={label}
        aria-checked={enabled}
        onClick={() => apply({ field, value: !enabled })}
      >
        <span className={page.thumb} />
      </button>
    )
  }
  return (
    <section className={page.group}>
      <h2 className={page.groupTitle}>{desktopText(locale, 'settings.group_notifications')}</h2>
      <div className={page.cards}>
        {cards.map((rows) => (
          <div className={styles.card} key={rows[0]!.field}>
            {rows.map(({ field, label, description, icon }, index) => {
              const retry = failed[field]
              return (
                <Fragment key={field}>
                  {index > 0 && <div className={styles.divider} />}
                  <div className={styles.row} data-compact={!description}>
                    <div className={styles.label}>
                      <svg
                        width="16"
                        height="16"
                        viewBox="0 0 24 24"
                        stroke="currentColor"
                        strokeWidth="2"
                        strokeLinecap="round"
                        strokeLinejoin="round"
                        fill="none"
                        aria-hidden="true"
                      >
                        <path d={icon} />
                      </svg>
                      <div className={page.info}>
                        <h2 className={page.label}>
                          <SettingTitle>{label}</SettingTitle>
                        </h2>
                        {description && <div className={page.description}>{description}</div>}
                        {retry && (
                          <Retry type="button" onClick={() => apply(retry)}>
                            Could not save this setting. Retry
                          </Retry>
                        )}
                      </div>
                    </div>
                    {control(field, label)}
                  </div>
                </Fragment>
              )
            })}
          </div>
        ))}
      </div>
    </section>
  )
}

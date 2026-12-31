import { Menu } from 'one/ui'
import { useEffect } from 'react'
import { desktopTheme, previewTheme, type appearanceRows } from './appearance-settings'
import { PickerIcon } from './picker-icon'
import styles from './appearance-menu.style'
import menu from './desktop-home.style'
import type { sidebarSettings } from './display-preferences'

type MicrophoneRow = {
  field: 'voiceInputDeviceUid'
  label: string
  options: { value: string; label: string }[]
  formatValue: () => string
}

type Row =
  | MicrophoneRow
  | ReturnType<typeof appearanceRows>[number]
  | ReturnType<typeof sidebarSettings>[number]
export function AppearanceMenu({
  row,
  value,
  change,
}: {
  row: Row
  value: string
  change: (value: string) => void
}) {
  const { field, options, label } = row
  const slot = field === 'mode' || field === 'light' || field === 'dark' ? field : null
  function preview(value: string) {
    if (slot) previewTheme(slot, value)
  }
  useEffect(
    () => () => {
      if (slot) desktopTheme.preview = null
    },
    [slot],
  )
  const selected =
    options.find((o) => o.value === value)?.label ??
    ('formatValue' in row ? row.formatValue?.(value) : undefined)
  return (
    <Menu.Root
      onOpenChange={(open) => {
        if (!open && slot) desktopTheme.preview = null
        if (open && (slot === 'light' || slot === 'dark')) preview(value)
      }}
    >
      <Menu.Trigger
        aria-label={label + ' ' + selected}
        className={styles.trigger}
        data-wide={
          slot === 'light' ||
          slot === 'dark' ||
          field === 'sidebarDraftPreviewColor' ||
          field === 'markdown' ||
          field === 'compactOnSend'
        }
        data-count={field === 'recentTranscriptLimit'}
        data-day={
          field === 'voiceInputDeviceUid' ||
          field === 'sidebarDayStartHour' ||
          field === 'dormantAfterDays'
        }
      >
        {selected}
        <svg
          width="12"
          height="12"
          viewBox="0 0 24 24"
          aria-hidden="true"
          stroke="currentColor"
          strokeWidth="2"
          fill="none"
        >
          <path d="m6 9 6 6 6-6" />
        </svg>
      </Menu.Trigger>
      <Menu.Popup className={menu.taskMenu}>
        {options.map((option) => (
          <Menu.Item
            key={option.value}
            className={menu.taskMenuItem}
            onMouseEnter={() => preview(option.value)}
            onFocus={() => preview(option.value)}
            onClick={() => change(option.value)}
          >
            {option.label}
            {value === option.value && <PickerIcon icon="check" />}
          </Menu.Item>
        ))}
      </Menu.Popup>
    </Menu.Root>
  )
}

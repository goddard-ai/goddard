import { One } from 'one'
import { createContext, useContext, type RefObject } from 'react'
import type { SettingsPage } from './palette-settings'
import { type settingJump, settingJumpKey } from './settings-search'
import styles from './setting-title.style'

export const SettingNavigation = createContext<{
  page: SettingsPage
  searching: boolean
  visit(page: SettingsPage, title: string): void
  jump: RefObject<ReturnType<typeof settingJump> | null>
} | null>(null)

export function SettingTitle({ children: title }: { children: string }) {
  const navigation = useContext(SettingNavigation)
  if (!navigation) return title
  const { page, searching, visit, jump } = navigation
  if (!searching) {
    return (
      <span
        ref={(element) => {
          jump.current?.bind(page, title, element)
        }}
      >
        {title}
      </span>
    )
  }
  return (
    <span
      role="link"
      tabIndex={0}
      className={styles.link}
      onClick={(event) => {
        event.stopPropagation()
        if (event.detail !== 0) void One.Clipboard.setString(title).catch(() => {})
        visit(page, title)
      }}
      onKeyDown={(event) => {
        if (!settingJumpKey(event)) return
        event.preventDefault()
        event.stopPropagation()
        visit(page, title)
      }}
    >
      {title}
    </span>
  )
}

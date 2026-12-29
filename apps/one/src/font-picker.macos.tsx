import { defaultFamilies, fontStack } from './font-stack'
import { NSFontManager } from 'one/macos/AppKit'
import { Popover, Input, VirtualList } from 'one/ui'
import type { VirtualListHandle } from 'one'
import { createButton } from 'onyxia/pandacss'
import { useContext, useEffect, useMemo, useRef, useState } from 'react'
import { DesktopLanguage, desktopText } from './desktop-language'
import { filterFamilies, installedFamilies, moveFontCursor, type FontField } from './font-families'
import { PickerIcon } from './picker-icon'
import menu from './appearance-menu.style'
import search from './composer-workspace.style'
import styles from './font-picker.macos.style'

const Pick = createButton(() => styles.row)
let cached: string[] | undefined
export function FontPicker({
  field,
  label,
  value,
  change,
}: {
  field: FontField
  label: string
  value: string
  change: (family: string) => void
}) {
  const locale = useContext(DesktopLanguage)
  const title = (name: string) =>
    name === defaultFamilies.uiFontFamily ? desktopText(locale, 'settings.system_font') : name
  const [open, setOpen] = useState(false)
  const [names, setNames] = useState<string[]>([])
  const [query, setQuery] = useState('')
  const [cursor, setCursor] = useState<number | null>(null)
  const input = useRef<HTMLInputElement>(null)
  const list = useRef<VirtualListHandle>(null)
  const rows = useMemo(() => filterFamilies(names, query), [names, query])
  useEffect(() => {
    if (!open) return
    const frame = requestAnimationFrame(() => input.current?.focus())
    const load = setTimeout(() => {
      try {
        cached ??= installedFamilies(NSFontManager.shared.availableFontFamilies)
        setNames(cached)
      } catch {
        setNames(installedFamilies([value]))
      }
    }, 0)
    return () => {
      cancelAnimationFrame(frame)
      clearTimeout(load)
    }
  }, [open, value])
  useEffect(() => {
    const index = cursor ?? rows.indexOf(value)
    if (open && index >= 0 && index < rows.length)
      list.current?.scrollToIndex({ index, animated: false, viewPosition: 0.5 })
  }, [open, rows, cursor, value])
  function choose(name: string) {
    setOpen(false)
    if (name !== value) change(name)
  }
  const placeholder = desktopText(locale, 'input.search_fonts')
  return (
    <Popover.Root
      open={open}
      onOpenChange={(next) => {
        setOpen(next)
        if (next) {
          setNames(cached ?? [value])
          setQuery('')
          setCursor(null)
        }
      }}
    >
      <Popover.Trigger className={menu.trigger} data-font={true} aria-label={label + ' ' + title(value)}>
        <span className={styles.name}>{title(value)}</span>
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
      </Popover.Trigger>
      {open && (
        <Popover.Popup
          className={styles.panel}
          side="bottom"
          align="end"
          sideOffset={6}
          aria-label={label}
        >
          <div className={styles.header}>
            <div className={search.field}>
              <PickerIcon icon="search" size={13} />
              <Input
                ref={input}
                className={search.input}
                aria-label={placeholder}
                placeholder={placeholder}
                value={query}
                onValueChange={(text) => {
                  setQuery(text)
                  setCursor(text.trim() ? 0 : null)
                }}
                onKeyDown={(event) => {
                  if (event.nativeEvent.isComposing) return
                  if (event.key === 'ArrowDown' || event.key === 'ArrowUp')
                    setCursor(moveFontCursor(cursor, rows.length, event.key === 'ArrowDown'))
                  else if (event.key === 'Enter') {
                    const name = rows[cursor ?? 0]
                    if (name) choose(name)
                  } else if (event.key === 'Escape') setOpen(false)
                  else return
                  event.preventDefault()
                  event.stopPropagation()
                }}
              />
            </div>
          </div>
          {rows.length ? (
            <div className={styles.list} style={{ height: Math.min(rows.length, 10) * 30 }}>
              <VirtualList
                ref={list}
                items={rows}
                itemKey={(name) => name}
                estimatedRowHeight={30}
                style={{ flex: 1, minHeight: 0 }}
                renderItem={(name) => (
                  <Pick
                    type="button"
                    aria-pressed={name === value}
                    data-active={cursor !== null && rows[cursor] === name}
                    onClick={() => choose(name)}
                  >
                    <span
                      className={styles.name}
                      style={{ fontFamily: fontStack(name, field === 'codeFontFamily') }}
                    >
                      {title(name)}
                    </span>
                    {name === defaultFamilies[field] && (
                      <span className={styles.badge}>
                        {desktopText(locale, 'settings.default_font')}
                      </span>
                    )}
                    {name === value && <PickerIcon icon="check" size={14} />}
                  </Pick>
                )}
              />
            </div>
          ) : (
            <div role="status" className={styles.empty}>
              {desktopText(locale, 'settings.no_fonts')}
            </div>
          )}
        </Popover.Popup>
      )}
    </Popover.Root>
  )
}

import { useContext, useState, useRef, useEffect, useMemo } from 'react'
import { Popover, Input, VirtualList } from 'one/ui'
import type { VirtualListHandle } from 'one'
import { createButton } from 'onyxia/pandacss'
import type { ProviderKind } from '@waku/client'
import { DesktopLanguage, desktopText } from './desktop-language'
import { ProviderMark } from './provider-mark'
import { providers } from './sidebar-model-detail'
import { PickerIcon } from './picker-icon'
import picker from './model-picker-control.style'
import search from './composer-workspace.style'
import keyboard from './workspace-keyboard-picker.style'

const Pick = createButton(() => picker.pick)

type Choice = {
  key: string
  label: string
  subtitle: string
  target: { provider: ProviderKind } | null
}

export function SettingsModelPicker<T extends Choice>({
  label,
  title,
  selected,
  choices,
  change,
  disabled,
  triggerClass,
  onOpen,
}: {
  label: string
  title: string
  selected: string
  choices: (query: string) => T[]
  change: (row: T) => void
  disabled: boolean
  triggerClass: string
  onOpen?(): void
}) {
  const locale = useContext(DesktopLanguage)
  const [open, setOpen] = useState(false)
  const [query, setQuery] = useState('')
  const [active, setActive] = useState<string>()
  const input = useRef<HTMLInputElement>(null)
  const list = useRef<VirtualListHandle>(null)
  const rows = useMemo(() => (open ? choices(query) : []), [open, query, choices])
  const index = Math.max(
    0,
    rows.findIndex((item) => item.key === (active ?? selected)),
  )
  useEffect(() => {
    if (!open) return
    const frame = requestAnimationFrame(() => input.current?.focus())
    return () => cancelAnimationFrame(frame)
  }, [open])
  useEffect(() => {
    if (open && rows.length)
      list.current?.scrollToIndex({ index, animated: false, viewPosition: 0.5 })
  }, [index, open, rows.length])
  function choose(row: T) {
    setOpen(false)
    if (!disabled && row.key !== selected) change(row)
  }
  return (
    <Popover.Root
      open={open}
      onOpenChange={(next) => {
        if (next) onOpen?.()
        setOpen(next)
        setQuery('')
        setActive(undefined)
      }}
    >
      <Popover.Trigger
        className={triggerClass}
        aria-label={label + ' ' + title}
        disabled={disabled}
      >
        {title}
      </Popover.Trigger>
      {open && (
        <Popover.Popup
          side="bottom"
          align="end"
          sideOffset={6}
          className={picker.panel}
          aria-label={label}
        >
          <div className={picker.body}>
            <div className={search.header}>
              <div className={search.field}>
                <PickerIcon icon="search" />
                <Input
                  className={search.input}
                  ref={input}
                  aria-label={desktopText(locale, 'input.search_models')}
                  placeholder={desktopText(locale, 'input.search_models')}
                  value={query}
                  onValueChange={(v) => {
                    setQuery(v)
                    setActive(undefined)
                  }}
                  onKeyDown={(event) => {
                    if (event.nativeEvent.isComposing) return
                    if (event.key === 'Escape' && query) {
                      setQuery('')
                      setActive(undefined)
                    } else if (event.key === 'Enter' && rows[index]) choose(rows[index]!)
                    else if ((event.key === 'ArrowUp' || event.key === 'ArrowDown') && rows.length)
                      setActive(
                        rows[
                          (index + (event.key === 'ArrowUp' ? -1 : 1) + rows.length) % rows.length
                        ]!.key,
                      )
                    else return
                    event.preventDefault()
                    event.stopPropagation()
                  }}
                />
              </div>
            </div>
            <div className={picker.list}>
              {rows.length ? (
                <VirtualList
                  ref={list}
                  items={rows}
                  itemKey={(row) => row.key}
                  estimatedRowHeight={58}
                  style={{ flex: 1, minHeight: 0 }}
                  renderItem={(row) => (
                    <div
                      className={picker.row}
                      data-selected={selected === row.key}
                      data-active={rows[index]?.key === row.key}
                    >
                      <Pick
                        type="button"
                        aria-pressed={selected === row.key}
                        onClick={() => choose(row)}
                      >
                        <span className={picker.detail}>
                          <span className={keyboard.name}>{row.label}</span>
                          <span className={keyboard.provider}>
                            {row.target && (
                              <ProviderMark name={providers[row.target.provider].icon} size={12} />
                            )}
                            {row.subtitle}
                          </span>
                        </span>
                      </Pick>
                    </div>
                  )}
                />
              ) : (
                <div role="status" className={picker.empty}>
                  {desktopText(locale, 'models.none_found')}
                </div>
              )}
            </div>
          </div>
        </Popover.Popup>
      )}
    </Popover.Root>
  )
}

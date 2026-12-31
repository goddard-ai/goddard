import { pickerHandoff } from './terminal-picker'
import { keyboardOptions } from './keyboard-options'
import { usePickerFavorite } from './picker-favorite'
import { useDesktopMenuCommand } from './desktop-menu-command'
import { createContext, useContext, useLayoutEffect, useRef, useState, type RefObject } from 'react'
import { Dialog, Input, VirtualList } from 'one/ui'
import type { VirtualListHandle } from 'one'
import { createButton } from 'onyxia/pandacss'
import type { BranchMetadata } from '@waku/client'
import { DesktopLanguage, desktopText } from './desktop-language'
import { desktopShortcutProfile } from './desktop-shortcuts.macos'
import { PickerIcon } from './picker-icon'
import type { WorkspaceCommand } from './workspace-keyboard-picker'
import { workspaceHold, workspaceKeys } from './workspace-keyboard'
import { branchOptions, releaseBranch, stepBranch, type BranchCursor } from './branch-keyboard'
import type { branchSelection } from './branch-choice'
import { reviewRowAlignment } from './review-tree'
import shared from './workspace-keyboard-picker.style'
import common from './composer-workspace.style'
import styles from './branch-keyboard-picker.style'

export const BranchCommandHost = createContext<RefObject<WorkspaceCommand | null> | null>(null)
const Row = createButton(() => shared.row + ' ' + styles.row)

type Props = Pick<ReturnType<typeof branchSelection>, 'mode' | 'selected'> & {
  blocked: boolean
  snapshot: BranchMetadata
  refresh(): void
  pick(name: string): void
  create(name: string): void
}

export function BranchKeyboardPicker(props: Props) {
  const locale = useContext(DesktopLanguage)
  const host = useContext(BranchCommandHost)
  const latest = useRef(props)
  useLayoutEffect(() => {
    latest.current = props
  })
  const [cursor, setCursor] = useState<BranchCursor | null>(null)
  const current = useRef<BranchCursor | null>(null)
  const menuRef = useRef<ReturnType<typeof keyboardOptions> | null>(null)
  const [name, setName] = useState<string | null>(null)
  const branchName = useRef(name)
  branchName.current = name
  const input = useRef<HTMLInputElement>(null)
  const list = useRef<VirtualListHandle>(null)
  const viewport = useRef({ y: 0, height: 0 })
  const creating = name !== null
  const favoriteKey = usePickerFavorite(!!cursor && !creating && !props.blocked)
  function show(next: BranchCursor | null) {
    current.current = next
    setCursor(next)
    if (!next) {
      menuRef.current?.reset()
      branchName.current = null
      setName(null)
    }
  }
  function options(query: string, armed: boolean) {
    const { snapshot, selected, mode } = latest.current
    return branchOptions(snapshot.branches, selected, mode, query, armed)
  }
  useDesktopMenuCommand('branchPicker', !props.blocked && !creating, () => {
    if (current.current) show(null)
    else open(false)
  }, !!cursor)
  function open(armed: boolean) {
    const next = options('', armed)
    latest.current.refresh()
    if (next.rows.length) show(next)
  }
  function choose(index: number) {
    const row = current.current?.rows[index]
    if (!row?.enabled) return
    if (row.name === null) {
      setName('')
      current.current = null
    } else {
      show(null)
      latest.current.pick(row.name)
    }
  }
  useLayoutEffect(() => {
    // Keep the command registered while the palette owns the keyboard.
    if (props.blocked && cursor) show(null)
    const bytes = desktopShortcutProfile()
    const profile = workspaceKeys(bytes, 'branch')
    const menu = keyboardOptions(bytes)
    menuRef.current = menu
    function release(active: BranchCursor) {
      if (releaseBranch(active, false) === 'commit') choose(active.index)
      else {
        show({ ...active, armed: false })
        input.current?.focus()
      }
    }
    const command = {
      hint: profile.hint,
      open: () => open(false),
      terminal: pickerHandoff(
        () => current.current,
        (step) => {
          const active = current.current
          if (props.blocked || creating) return
          if (!active) return open(step === 'cycle')
          if (!active.armed) return
          if (step === 'cancel') show(null)
          else if (step === 'confirm') choose(active.index)
          else if (step === 'release') release(active)
          else if (step !== 'open') show(stepBranch(active, step === 'up' ? -1 : 1, step === 'cycle'))
        },
        () => !creating && !props.blocked && !document.querySelector('[role="dialog"], [role="alertdialog"], [role="menu"], [role="listbox"]'),
      ),
    }
    if (host) host.current = command
    function down(raw: Event) {
      const event = raw as KeyboardEvent
      const active = current.current
      if (
        props.blocked ||
        event.defaultPrevented ||
        event.isComposing ||
        (!active && !creating &&
          document.querySelector(
            '[role="dialog"], [role="alertdialog"], [role="menu"], [role="listbox"]',
          ))
      ) {
        menu.reset()
        profile.reset()
        return
      }
      if (active && favoriteKey.current?.(event, () => show(null))) {
        menu.reset()
        profile.reset()
        return
      }
      const match = creating ? null : profile.match(event)
      const action = !match && (active || creating) ? menu.match(event, document.activeElement === input.current) : null
      if (!match && !action) return
      if (match) menu.reset()
      event.preventDefault()
      event.stopImmediatePropagation()
      if (match === 'prefix') return
      if (match) {
        const armed = workspaceHold(event)
        if (active) show(stepBranch({ ...active, armed }, 1, true))
        else open(armed)
      } else if (action === 'dismiss') show(null)
      else if (action === 'confirm') {
        if (creating) {
          const value = branchName.current?.trim()
          if (!value) return
          show(null)
          latest.current.create(value)
        } else if (active) choose(active.index)
      } else if (active && (action === 'next' || action === 'previous')) {
        show(stepBranch(active, action === 'next' ? 1 : -1))
      }
    }
    function up(raw: Event) {
      const active = current.current
      if (!active) return
      const action = releaseBranch(active, workspaceHold(raw as KeyboardEvent))
      if (action === 'ignore') return
      raw.preventDefault()
      raw.stopImmediatePropagation()
      release(active)
    }
    function blur() {
      profile.reset()
      show(null)
    }
    document.addEventListener('keydown', down, true)
    document.addEventListener('keyup', up, true)
    window.addEventListener('blur', blur)
    return () => {
      if (host?.current === command) host.current = null
      document.removeEventListener('keydown', down, true)
      document.removeEventListener('keyup', up, true)
      window.removeEventListener('blur', blur)
    }
  }, [host, creating, props.blocked])
  const visible = !!cursor
  useLayoutEffect(() => {
    if (visible) input.current?.focus()
  }, [visible, creating])
  useLayoutEffect(() => {
    if (!cursor || cursor.index < 0 || creating) return
    const viewPosition = reviewRowAlignment(cursor.index, 52, viewport.current)
    if (viewPosition != null)
      list.current?.scrollToIndex({ index: cursor.index, animated: false, viewPosition })
  }, [cursor, creating])
  const placeholder = desktopText(
    locale,
    creating ? 'input.new_branch_name' : 'input.search_branches',
  )
  return (
    <Dialog.Root
      open={visible}
      onOpenChange={(open) => {
        if (!open) show(null)
      }}
    >
      <Dialog.Viewport>
        <Dialog.Backdrop />
        <Dialog.Popup className={shared.card}>
          <Dialog.Title className={shared.title}>
            {desktopText(
              locale,
              creating ? 'keyboard_options.create_branch' : 'keyboard_options.choose_branch',
            )}
          </Dialog.Title>
          {creating ? (
            <div className={styles.create}>
              <div className={styles.name}>
                <Input
                  autoFocus
                  ref={input}
                  className={common.input}
                  value={name}
                  onValueChange={setName}
                  placeholder={placeholder}
                  aria-label={placeholder}
                />
              </div>
              {desktopText(locale, 'branches.create_hint')}
            </div>
          ) : (
            cursor && (
              <>
                <div className={styles.search}>
                  <div className={styles.field}>
                    <PickerIcon icon="search" size={15} />
                    <Input
                      autoFocus
                      ref={input}
                      className={common.input}
                      value={cursor.query}
                      placeholder={placeholder}
                      aria-label={placeholder}
                      onValueChange={(query) => {
                        const active = current.current
                        if (active) show({ ...options(query, active.armed), cycled: active.cycled })
                      }}
                    />
                  </div>
                </div>
                {cursor.rows.length ? (
                  <div
                    className={styles.list}
                    style={{ height: Math.min(cursor.rows.length * 52, 440) + 'px' }}
                  >
                    <VirtualList
                      ref={list}
                      items={cursor.rows}
                      itemKey={(row) => row.name ?? 'create branch'}
                      estimatedRowHeight={52}
                      style={{ flex: 1, minHeight: 0 }}
                      onViewportLayout={(size) => {
                        viewport.current.height = size.height
                      }}
                      onScroll={(event) => {
                        viewport.current.y = event.offset.y
                      }}
                      renderItem={(row, index) => (
                        <Row
                          type="button"
                          tabIndex={-1}
                          disabled={!row.enabled}
                          aria-pressed={row.selected}
                          data-active={index === cursor.index}
                          onClick={() => choose(index)}
                        >
                          <PickerIcon icon={row.name === null ? 'plus' : 'branch'} size={14} />
                          <span className={shared.label}>
                            {row.name ??
                              desktopText(locale, 'branches.create_and_checkout_ellipsis')}
                          </span>
                          {row.selected && <PickerIcon icon="check" size={12} />}
                        </Row>
                      )}
                    />
                  </div>
                ) : (
                  <div className={styles.empty}>{desktopText(locale, 'branches.none_found')}</div>
                )}
              </>
            )
          )}
          <Dialog.Description className={shared.hint}>
            {desktopText(locale, 'keyboard_options.keyboard_hint')}
          </Dialog.Description>
        </Dialog.Popup>
      </Dialog.Viewport>
    </Dialog.Root>
  )
}

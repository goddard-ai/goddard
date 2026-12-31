import { keyboardOptions } from './keyboard-options'
import { usePickerFavorite } from './picker-favorite'
import { useDesktopMenuCommand } from './desktop-menu-command'
import { discoverPickerModels } from './model-discovery'
import { routingReady } from './auto-route'
import { supportsRouteEnvironment } from './execution-environment'
import {
  createContext,
  type RefObject,
  useContext,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from 'react'
import type { VirtualListHandle } from 'one'
import { Dialog, Input, Popover, Tooltip, VirtualList } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import type { AgentSession, ProviderKind, ProviderModel, WakuClient } from '@waku/client'
import { DesktopLanguage, desktopText } from './desktop-language'
import { DesktopFavorites, favoriteKeys, type ModelFavorite } from './model-favorites'
import { desktopShortcutProfile } from './desktop-shortcuts.macos'
import { providers } from './sidebar-model-detail'
import { ProviderMark } from './provider-mark'
import { AccessIcon } from './workspace-keyboard-picker'
import { PickerIcon } from './picker-icon'
import { zapMark } from './provider-marks'
import {
  type ModelCommand,
  filterModels,
  modelLabel,
  modelPickerKeys,
  modelRows,
  movePickerFavorite,
  providerQuery,
  togglePickerFavorite,
  type ModelRow,
} from './model-picker'
import styles from './model-picker-control.style'
import common from './composer-workspace.style'
import keyboard from './workspace-keyboard-picker.style'

const Jump = createButton(() => styles.jump)
const Pick = createButton(() => styles.pick)
const Star = createButton(() => styles.star)

export const ModelCommandHost = createContext<RefObject<ModelCommand | null> | null>(null)

export function ModelPickerControl({
  client,
  task,
  models,
  locked,
  allowAuto,
  disabled,
  terminalFocused,
  chipDisabled,
  choose,
}: {
  client: WakuClient | null
  task: AgentSession
  models: ProviderModel[]
  allowAuto: boolean
  locked: boolean
  disabled: boolean
  terminalFocused?: () => boolean
  chipDisabled?: boolean
  choose: (favorite: ModelFavorite | 'auto') => void
}) {
  const locale = useContext(DesktopLanguage)
  const host = useContext(ModelCommandHost)
  const { slots, recent, saveSlots, openJev } = useContext(DesktopFavorites)
  type PickerRow =
    | ModelRow
    | {
        key: 'auto'
        combo: 'auto'
        label: string
        subtitle: string
        selected: boolean
        favorite?: number
        detail?: never
      }
  const [surface, setSurface] = useState<'panel' | 'modal' | null>(null)
  const favoriteKey = usePickerFavorite(!!surface && !disabled)
  const [query, setQuery] = useState('')
  const [active, setActive] = useState<string | null>(null)
  const [catalog, setCatalog] = useState(new Map<ProviderKind, ProviderModel[]>())
  const [configured, setConfigured] = useState(false)
  const [ready, setReady] = useState(false)
  const [loading, setLoading] = useState(false)
  const [error, setError] = useState('')
  const [parked, setParked] = useState(new Map<string, { combo: ModelFavorite; index: number }>())
  const [profile, setProfile] = useState<{ hint?: string; hints: Map<number, string> }>()
  const list = useRef<VirtualListHandle>(null)
  const input = useRef<HTMLInputElement>(null)
  const stepped = useRef<PickerRow | null>(null)
  const bodyRef = useRef<HTMLDivElement>(null)
  const drag = useRef<{
    pointer: number
    from: number
    bounds: DOMRect
    slots: typeof slots
    x: number
    y: number
    moving: boolean
  } | null>(null)
  const [preview, setPreview] = useState<{
    label: string
    x: number
    y: number
    target?: number
  } | null>(null)
  const suppressClick = useRef(false)
  const blocked = disabled || !client?.connected
  useDesktopMenuCommand('modelPicker', !blocked, () => open(surface ? null : 'modal'), !!surface)
  const trigger = modelLabel(locale, task, models)
  const all = useMemo(
    () => (surface ? modelRows(locale, task, catalog, slots, recent, parked) : []),
    [surface, locale, task, catalog, slots, recent, parked],
  )
  const auto =
    allowAuto &&
    configured &&
    [...catalog.keys()].some((kind) => supportsRouteEnvironment(task, kind))
  const rows = useMemo<PickerRow[]>(() => {
    const result: PickerRow[] = filterModels(all, query)
    const label = desktopText(locale, 'models.auto')
    if (
      auto &&
      query
        .toLowerCase()
        .trim()
        .split(/\s+/)
        .every((token) => (label + ' Auto Jev').toLowerCase().includes(token))
    ) {
      const index = slots.indexOf('auto')
      const position =
        index < 0
          ? 0
          : result.filter((row) => row.favorite !== undefined && row.favorite < index).length
      result.splice(position, 0, {
        key: 'auto',
        combo: 'auto',
        label,
        subtitle: desktopText(locale, 'models.auto_hint'),
        selected: !!trigger.auto,
        favorite: index < 0 ? undefined : index,
      })
    }
    return result
  }, [all, query, locale, auto, slots, trigger.auto])
  const sections = [...new Set(all.map((row) => row.section))]
  const selected = rows.find((row) => row.selected)
  const highlight = active ?? (surface === 'modal' ? (query ? rows[0]?.key : selected?.key) : undefined)
  const title = desktopText(locale, 'command_palette.choose_model')
  function open(next: typeof surface) {
    options.current?.reset()
    drag.current = null
    setPreview(null)
    setQuery('')
    setActive(null)
    setParked(new Map())
    setError('')
    stepped.current = null
    setConfigured(false)
    setReady(false)
    setCatalog(new Map())
    setLoading(!!next)
    setSurface(next)
  }
  useEffect(() => {
    if (!surface || !client || blocked) return
    let live = true
    void discoverPickerModels(
      client,
      locked ? task.provider : undefined,
      () => live,
      (kind, models) => {
        setCatalog((current) => new Map(current).set(kind, models))
      },
      (settings) => {
        setConfigured(!!settings.eval)
        setReady(routingReady(settings))
      },
    )
      .catch((cause) => {
        if (live) setError(String(cause))
      })
      .finally(() => {
        if (live) setLoading(false)
      })
    const frame = requestAnimationFrame(() => input.current?.focus())
    return () => {
      live = false
      cancelAnimationFrame(frame)
    }
  }, [surface, client, blocked, locked, task.provider])
  const lastClient = useRef(client)
  useLayoutEffect(() => {
    if (surface && (blocked || lastClient.current !== client)) open(null)
    lastClient.current = client
  }, [blocked, surface, client])
  function pick(row: PickerRow) {
    if (blocked || (row.combo === 'auto' && !ready)) return
    open(null)
    choose(row.combo)
  }
  function search(text: string) {
    setActive(null)
    stepped.current = null
    setQuery(text)
    list.current?.scrollToIndex({ index: 0, animated: false, viewPosition: 0 })
  }
  function move(direction: number, chord = false) {
    if (!rows.length) return
    const current = rows.findIndex(
      (row) => row.key === (stepped.current?.key ?? highlight ?? selected?.key),
    )
    const next =
      current < 0
        ? direction > 0
          ? 0
          : rows.length - 1
        : (current + direction + rows.length) % rows.length
    const row = rows[next]!
    stepped.current = chord ? row : null
    setActive(row.key)
  }
  const reveal = highlight ?? (!query ? selected?.key : undefined)
  const index = rows.findIndex((row) => row.key === reveal)
  useLayoutEffect(() => {
    if (!surface || index < 0) return
    const frame = requestAnimationFrame(() =>
      list.current?.scrollToIndex({ index, animated: false, viewPosition: 0.5 }),
    )
    return () => cancelAnimationFrame(frame)
  }, [surface, index])
  const options = useRef<ReturnType<typeof keyboardOptions> | null>(null)
  const bindings = useRef<ReturnType<typeof modelPickerKeys> | null>(null)
  useLayoutEffect(() => {
    const bytes = desktopShortcutProfile()
    options.current = keyboardOptions(bytes)
    const keys = modelPickerKeys(bytes)
    bindings.current = keys
    setProfile({ hint: keys.hint, hints: favoriteKeys(bytes).hints })
  }, [])
  useLayoutEffect(() => {
    if (!host || blocked || !client || surface) return
    const command = {
      client,
      taskId: task.id,
      hint: bindings.current?.hint,
      open: () => {
        if (host.current === command && client.connected) open('modal')
      },
    }
    host.current = command
    return () => {
      if (host.current === command) host.current = null
    }
  }, [host, blocked, client, task.id, surface])
  useLayoutEffect(() => {
    const keys = bindings.current!
    const menu = options.current!
    function down(raw: Event) {
      const event = raw as KeyboardEvent
      if (
        blocked ||
        (!surface && terminalFocused?.()) ||
        event.defaultPrevented ||
        event.isComposing
      ) {
        menu.reset()
        keys.reset()
        return
      }
      if (surface && favoriteKey.current?.(event, () => open(null))) {
        menu.reset()
        keys.reset()
        return
      }
      const match = keys.match(event)
      if (match) {
        menu.reset()
        if (
          !surface &&
          (match === 'backward' ||
            document.querySelector(
              '[role="dialog"], [role="alertdialog"], [role="menu"], [role="listbox"]',
            ))
        )
          return
        event.preventDefault()
        event.stopImmediatePropagation()
        if (match === 'prefix') return
        if (!surface) open('modal')
        else move(match === 'forward' ? 1 : -1, event.metaKey)
        return
      }
      if (!surface) return
      if (drag.current?.moving && event.key === 'Escape') {
        cancelDrag()
      } else if (
        event.altKey &&
        !event.metaKey &&
        !event.ctrlKey &&
        (event.key === 'ArrowUp' || event.key === 'ArrowDown')
      ) {
        const from = favoriteAt(document.activeElement)
        if (from === undefined) return
        const visible = rows.filter((row) => row.favorite !== undefined)
        const i = visible.findIndex((row) => row.favorite === from)
        const target = visible[i + (event.key === 'ArrowUp' ? -1 : 1)]
        if (i >= 0 && target) reorder(from, target.favorite!)
      } else if (surface === 'modal') {
        const editing = document.activeElement === input.current
        const action = menu.match(event, editing, true)
        if (!action || (action === 'confirm' && !editing)) return
        if (action === 'dismiss') open(null)
        else if (action === 'previous' || action === 'backward') move(-1)
        else if (action === 'next') move(1)
        else if (action === 'confirm') {
          const row = rows.find((row) => row.key === highlight) ?? rows[0]
          if (row) pick(row)
        }
      } else if (event.key === 'Escape') {
        if (query) search('')
        else open(null)
      } else if (event.key === 'ArrowUp' || event.key === 'ArrowDown')
        move(event.key === 'ArrowUp' ? -1 : 1)
      else if (event.key === 'Enter' && document.activeElement === input.current) {
        const row = rows.find((row) => row.key === highlight) ?? rows[0]
        if (row && !event.repeat) pick(row)
      } else return
      event.preventDefault()
      event.stopImmediatePropagation()
    }
    function up(raw: Event) {
      if (!surface || (raw as KeyboardEvent).metaKey || !stepped.current) return
      const row = rows.find((row) => row.key === stepped.current?.key)
      stepped.current = null
      if (row) pick(row)
    }
    function blur() {
      keys.reset()
      if (surface) open(null)
    }
    document.addEventListener('keydown', down, true)
    document.addEventListener('keyup', up, true)
    window.addEventListener('blur', blur)
    return () => {
      document.removeEventListener('keydown', down, true)
      document.removeEventListener('keyup', up, true)
      window.removeEventListener('blur', blur)
    }
  })
  function toggle(row: PickerRow) {
    if (!saveSlots) return
    if (row.combo === 'auto') {
      try {
        saveSlots(
          slots.includes('auto') ? slots.filter((item) => item !== 'auto') : [...slots, 'auto'],
        )
        setError('')
      } catch (cause) {
        setError(String(cause))
      }
      return
    }
    const next = togglePickerFavorite(slots, row.combo, catalog)
    const pinned = new Map(parked)
    if (row.favorite !== undefined)
      pinned.set(row.key, {
        combo: row.combo,
        index: all.findIndex((item) => item.key === row.key),
      })
    else pinned.delete(row.key)
    try {
      saveSlots(next)
      setParked(pinned)
      setError('')
    } catch (cause) {
      setError(String(cause))
    }
  }
  function favoriteAt(element: Element | null) {
    const row = element?.closest('[data-favorite-slot]')
    if (!row || !bodyRef.current?.contains(row)) return
    return Number(row.getAttribute('data-favorite-slot'))
  }
  function reorder(from: number, to: number) {
    const next = movePickerFavorite(slots, from, to)
    if (!saveSlots || next === slots) return
    try {
      saveSlots(next)
      setActive(rows.find((row) => row.favorite === from)?.key ?? null)
      stepped.current = null
      setError('')
    } catch (cause) {
      setError(String(cause))
    }
  }
  function cancelDrag() {
    drag.current = null
    setPreview(null)
  }
  function renderRow(row: PickerRow) {
    const starred = row.favorite !== undefined
    const shortcut = starred ? profile?.hints.get(row.favorite!) : undefined
    return (
      <div
        className={styles.row}
        data-active={highlight === row.key}
        data-selected={row.selected}
        data-favorite-slot={row.favorite}
        data-drop={starred && preview?.target === row.favorite}
        onPointerDown={(event) => {
          if (event.button !== 0) return
          suppressClick.current = false
          if (row.favorite === undefined || !saveSlots) return
          const button = (event.target as Element).closest('button')
          // Capture on the pressed button so ordinary clicks still reach it.
          ;(button ?? event.currentTarget).setPointerCapture(event.pointerId)
          drag.current = {
            bounds: bodyRef.current!.getBoundingClientRect(),
            pointer: event.pointerId,
            from: row.favorite,
            slots,
            x: event.clientX,
            y: event.clientY,
            moving: false,
          }
        }}
        onPointerMove={(event) => {
          const state = drag.current
          if (
            !state ||
            state.pointer !== event.pointerId ||
            state.from !== row.favorite ||
            !(event.buttons & 1)
          )
            return
          if (!state.moving) {
            if (Math.hypot(event.clientX - state.x, event.clientY - state.y) < 5) return
            state.moving = true
            suppressClick.current = true
          }
          const { bounds } = state
          const target = favoriteAt(document.elementFromPoint(event.clientX, event.clientY))
          setPreview({
            label: row.label,
            x: event.clientX - bounds.left + 8,
            y: event.clientY - bounds.top + 8,
            target,
          })
        }}
        onPointerUp={(event) => {
          const state = drag.current
          if (!state || state.pointer !== event.pointerId) return
          cancelDrag()
          if (!state.moving || state.slots !== slots) return
          const target = favoriteAt(document.elementFromPoint(event.clientX, event.clientY))
          if (target !== undefined) reorder(state.from, target)
        }}
        onPointerCancel={cancelDrag}
        onLostPointerCapture={cancelDrag}
        onClickCapture={(event) => {
          if (suppressClick.current && event.detail !== 0) {
            event.preventDefault()
            event.stopPropagation()
          }
        }}
      >
        <Pick
          type="button"
          disabled={row.combo === 'auto' && !ready}
          aria-pressed={row.selected}
          onClick={() => pick(row)}
        >
          <span className={styles.detail}>
            <span className={keyboard.name}>
              <span className={keyboard.truncate}>{row.label}</span>
              {row.detail && <span className={keyboard.trait}>{row.detail}</span>}
              {row.combo !== 'auto' && row.combo.fast && (
                <svg
                  role="img"
                  aria-label={desktopText(locale, 'keyboard_options.fast')}
                  width={11.5}
                  height={11.5}
                  viewBox={zapMark.viewBox}
                  fill="currentColor"
                >
                  {zapMark.paths.map((path, i) => (
                    <path key={i} {...path} />
                  ))}
                </svg>
              )}
            </span>
            <span className={keyboard.provider}>
              {row.combo === 'auto' ? (
                <AccessIcon icon="provider-typesafe" size={12} />
              ) : (
                <ProviderMark name={providers[row.combo.provider].icon} size={12} />
              )}
              {row.subtitle}
            </span>
          </span>
          {shortcut && <span className={styles.hint}>{shortcut}</span>}
        </Pick>
        {row.combo === 'auto' && !ready && (
          <Tooltip.Root>
            <Tooltip.Trigger
              className={styles.star}
              aria-label={desktopText(locale, 'models.auto_unavailable')}
            >
              <AccessIcon icon="alert" size={13} />
            </Tooltip.Trigger>
            <Tooltip.Popup className={common.tooltip}>
              {desktopText(locale, 'models.auto_unavailable')}
            </Tooltip.Popup>
          </Tooltip.Root>
        )}
        {row.combo === 'auto' && openJev && (
          <Star
            type="button"
            aria-label={desktopText(locale, 'settings.jev')}
            onClick={() => {
              open(null)
              openJev()
            }}
          >
            <AccessIcon icon="settings" size={15} />
          </Star>
        )}
        <Star
          type="button"
          aria-pressed={starred}
          aria-label={
            desktopText(locale, starred ? 'models.remove_favorite' : 'models.add_favorite') +
            ' ' +
            row.label
          }
          onClick={() => toggle(row)}
        >
          <AccessIcon icon={starred ? 'star-filled' : 'star'} size={14} />
        </Star>
      </div>
    )
  }
  const body = surface && (
    <div className={styles.body} ref={bodyRef}>
      {preview && (
        <div aria-hidden="true" className={styles.drag} style={{ left: preview.x, top: preview.y }}>
          <AccessIcon icon="star-filled" size={11} />
          {preview.label}
        </div>
      )}
      <div className={common.header}>
        <div className={common.field}>
          <PickerIcon icon="search" />
          <Input
            ref={input}
            className={common.input}
            value={query}
            placeholder={desktopText(locale, 'input.search_models')}
            aria-label={desktopText(locale, 'input.search_models')}
            onValueChange={search}
          />
        </div>
      </div>
      {error && (
        <div className={styles.empty} role="alert">
          {error}
        </div>
      )}
      <div className={styles.list}>
        {rows.length ? (
          <VirtualList
            ref={list}
            items={rows}
            itemKey={(row) => row.key}
            estimatedRowHeight={58}
            style={{ flex: 1, minHeight: 0 }}
            renderItem={renderRow}
          />
        ) : (
          <div className={styles.empty} role="status">
            {desktopText(
              locale,
              loading
                ? 'models.loading'
                : query
                  ? 'models.none_found'
                  : catalog.size
                    ? 'models.none_reported'
                    : 'models.no_providers_description',
            )}
          </div>
        )}
      </div>
    </div>
  )
  return (
    <>
      <Popover.Root
        open={surface === 'panel'}
        onOpenChange={(value) => {
          if (value || surface === 'panel') open(value ? 'panel' : null)
        }}
      >
        <Tooltip.Root>
          <Tooltip.Trigger
            render={
              <Popover.Trigger
                className={common.chip}
                disabled={blocked || chipDisabled}
                aria-label={title + ' ' + trigger.label}
              />
            }
          >
            {trigger.auto ? (
              <AccessIcon icon="provider-typesafe" size={14} />
            ) : (
              <ProviderMark name={providers[task.provider].icon} size={14} />
            )}
            <span className={common.label}>{trigger.label}</span>
            {trigger.auto && <span className={styles.suffix}>Jev</span>}
          </Tooltip.Trigger>
          <Tooltip.Popup className={common.tooltip}>
            {title}
            {profile?.hint && ' ' + profile.hint}
          </Tooltip.Popup>
        </Tooltip.Root>
        {surface === 'panel' && (
          <Popover.Popup
            side="top"
            align="start"
            sideOffset={6}
            className={styles.panel}
            aria-label={title}
          >
            <div className={styles.rail}>
              {sections.map((section) => (
                <Jump
                  type="button"
                  key={section}
                  aria-pressed={
                    section === 'favorites' || section === 'recent'
                      ? undefined
                      : query
                          .toLowerCase()
                          .split(/\s+/)
                          .includes('provider:' + section.toLowerCase())
                  }
                  aria-label={
                    section === 'favorites'
                      ? desktopText(locale, 'models.favorites')
                      : section === 'recent'
                        ? desktopText(locale, 'project_switcher.recently_used')
                        : providers[section].name
                  }
                  onClick={() => {
                    if (section === 'favorites' || section === 'recent') {
                      search('')
                      setActive(all.find((row) => row.section === section)?.key ?? null)
                    } else search(providerQuery(query, section))
                    input.current?.focus()
                  }}
                >
                  {section === 'favorites' || section === 'recent' ? (
                    <AccessIcon icon={section === 'favorites' ? 'star' : 'hourglass'} size={17} />
                  ) : (
                    <ProviderMark name={providers[section].icon} size={17} />
                  )}
                </Jump>
              ))}
            </div>
            {body}
          </Popover.Popup>
        )}
      </Popover.Root>
      <Dialog.Root
        open={surface === 'modal'}
        onOpenChange={(value) => {
          if (!value && surface === 'modal') open(null)
        }}
      >
        <Dialog.Viewport>
          <Dialog.Backdrop />
          <Dialog.Popup className={keyboard.card}>
            <Dialog.Title className={keyboard.title}>
              {desktopText(locale, 'keyboard_options.choose_model')}
            </Dialog.Title>
            <div className={styles.modal}>{surface === 'modal' && body}</div>
            <Dialog.Description className={keyboard.hint}>
              {desktopText(locale, 'keyboard_options.keyboard_hint')}
            </Dialog.Description>
          </Dialog.Popup>
        </Dialog.Viewport>
      </Dialog.Root>
    </>
  )
}

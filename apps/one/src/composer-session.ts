import type { RefObject } from 'react'
import type { mountComposerEditor } from './composer-host.macos'
import type { ComposerEditorEvent } from './composer-editor'
import { composerSelection, type ComposerEdit, type ComposerSelection } from './composer-edit-history'
import { pastePreview, type PasteHover } from './paste-preview'
import type { DraftPaste } from './panel-tabs'
import { pasteLabel, type InlinePaste, type replaceInlinePaste } from './composer-inline-pastes'
type Host = Awaited<ReturnType<typeof mountComposerEditor>>
export type PasteEditorTarget = DraftPaste & { left: number; top: number; bottom: number }
export type NativePaste = (text: string, chips?: true | readonly InlinePaste[]) => boolean
export type ComposerFieldProps = {
  owner: object
  input: RefObject<HTMLElement | null>
  enabled: boolean
  label: string
  picker: boolean
  read(): { text: string; pastes: readonly InlinePaste[] }
  change(text: string, pastes: readonly InlinePaste[], handoff?: ComposerEdit): void
  focus(): void
  blur(): void
  select(): void
  openPaste(source: DraftPaste): void
  editPaste?(source: PasteEditorTarget): void
  copyForCut(selection: ComposerSelection): boolean
  paste(insert: NativePaste): void
  classifyPaste(revision: string): void
  key(key: string, meta: boolean, repeat: boolean, shift: boolean): void
}

function matches(
  a: ReturnType<ComposerFieldProps['read']>,
  b: ReturnType<ComposerFieldProps['read']>,
) {
  return (
    a.text === b.text &&
    a.pastes.length === b.pastes.length &&
    a.pastes.every(({ start, end, revision }, i) => {
      const other = b.pastes[i]!
      return start === other.start && end === other.end && revision === other.revision
    })
  )
}

export function createComposerSession(
  mount: typeof mountComposerEditor,
  props: () => ComposerFieldProps,
  ready: () => void,
  fail: () => void,
  preview?: (hover: PasteHover | null) => void,
) {
  let host: Host | undefined
  let version = 0
  let detached = false
  let hovering = false
  function hidePreview() {
    if (hovering) preview?.(null)
    hovering = false
  }
  let classifyRevision: string | undefined
  let loading = false
  let focused = false
  let picker = false
  let label = ''
  let loaded: ReturnType<ComposerFieldProps['read']> | undefined
  let container: HTMLElement | null = null
  let timer: ReturnType<typeof setTimeout> | undefined
  let requested: ComposerSelection | undefined

  // Existing draft actions and pickers operate in expanded UTF-16 coordinates.
  // Keep their textarea interface at this boundary only.
  const field = {
    value: '',
    selectionStart: 0,
    selectionEnd: 0,
    selectionDirection: 'none',
    closest: (selector: string) => container?.closest(selector),
    focus: () => host?.focus(version),
    setSelectionRange(start: number, end: number) {
      field.selectionStart = start
      field.selectionEnd = end
      if (!loading) host?.select(version, start, end)
    },
  } as unknown as HTMLTextAreaElement

  function sync() {
    if (!host || detached || loading) return
    const current = props()
    if (picker !== current.picker) {
      picker = current.picker
      host.picker(picker)
    }
    const draft = current.read()
    if (loaded && matches(loaded, draft) && label === current.label) {
      // A full load discards AppKit undo and IME state. A category changes
      // only the attachment cell, even if typing moved it during evaluation.
      for (const [i, chip] of draft.pastes.entries()) {
        if (!chip.category || loaded.pastes[i]?.category === chip.category) continue
        host.relabel(
          chip.revision,
          chip.category,
          pasteLabel(draft.text.slice(chip.start, chip.end), chip.category),
        )
        loaded = {
          text: loaded.text,
          pastes: loaded.pastes.map((old, index) =>
            index === i ? { ...old, category: chip.category } : old,
          ),
        }
      }
      return
    }
    const source = current.input.current as HTMLTextAreaElement | null
    const selection =
      requested?.value === draft.text
        ? requested
        : source
          ? composerSelection(draft.text, source)
          : { value: draft.text, start: draft.text.length, end: draft.text.length }
    requested = undefined
    hidePreview()
    loading = true
    timer = setTimeout(fail, 3000)
    label = current.label
    host.load(version, { ...selection, pastes: draft.pastes }, label, true, !!current.editPaste)
  }

  function receive(event: ComposerEditorEvent) {
    if (detached || !host || event.version < version) return
    const current = props()
    if (event.kind === 'conflict' || event.kind === 'composing') {
      if (loading) fail()
      return
    }
    if (event.kind === 'hidePreview') return hidePreview()
    if (event.kind === 'preview') {
      hidePreview()
      if (
        !preview ||
        loading ||
        event.version !== version ||
        current.input.current !== field ||
        !container ||
        !loaded ||
        !matches(loaded, current.read())
      )
        return
      const chip = loaded.pastes.find((item) => item.revision === event.revision)
      if (!chip) return
      const text = pastePreview(loaded.text.slice(chip.start, chip.end))
      if (!text) return
      const bounds = container.getBoundingClientRect()
      hovering = true
      preview({ text, x: bounds.left + event.x, y: bounds.top + event.y })
      return
    }
    if ('draft' in event) {
      hidePreview()
      if (
        event.kind === 'changed' &&
        (current.input.current !== field || loading || !loaded || !matches(loaded, current.read()))
      ) {
        fail()
        return
      }
      // Backspace, Delete and typing over the last attachment destroy this
      // view's AppKit undo stack. Snapshot the expanded range before moving it.
      const before = event.kind === 'changed' && loaded?.pastes.length && !event.draft.pastes.length
        ? { ...composerSelection(field.value, field), pastes: current.read().pastes }
        : undefined
      clearTimeout(timer)
      loading = false
      version = event.version
      loaded = event.draft
      field.value = loaded.text
      field.selectionStart = event.draft.start
      field.selectionEnd = event.draft.end
      if (event.kind === 'changed') {
        // A keystroke can be in flight when the label arrives.
        const categories = new Map(
          current.read().pastes.map((paste) => [paste.revision, paste.category]),
        )
        current.change(
          loaded.text,
          loaded.pastes.map((paste) => {
            const category = categories.get(paste.revision)
            return category && !paste.category ? { ...paste, category } : paste
          }),
          before && { before, after: { ...composerSelection(field.value, field), pastes: [] } },
        )
        const revision = classifyRevision
        classifyRevision = undefined
        if (revision && loaded.pastes.some((paste) => paste.revision === revision))
          current.classifyPaste(revision)
        sync()
        current.select()
      } else if (matches(loaded, current.read())) {
        sync()
        ready()
      } else sync()
      return
    }
    if (current.input.current !== field) return
    if (event.kind === 'focus') {
      focused = true
      current.focus()
    } else if (event.kind === 'blur') {
      focused = false
      current.blur()
    } else if ('start' in event && !loading && loaded && matches(loaded, current.read())) {
      field.selectionStart = event.start
      field.selectionEnd = event.end
      if (event.kind === 'selection') current.select()
      else if (event.kind === 'openPaste' || event.kind === 'editPaste') {
        const chip = loaded.pastes.find((paste) => paste.revision === event.revision)
        if (chip && event.version === version) {
          const source = { revision: chip.revision, text: loaded.text.slice(chip.start, chip.end) }
          if (event.kind === 'editPaste' && current.editPaste && container) {
            const bounds = container.getBoundingClientRect()
            current.editPaste({
              ...source,
              left: bounds.left + event.left,
              top: bounds.top + event.top,
              bottom: bounds.top + event.bottom,
            })
          } else current.openPaste(source)
        }
      } else if (
        event.kind === 'cut' &&
        loaded.pastes.some((chip) => chip.end <= event.start || chip.start >= event.end)
      ) {
        // A remaining chip keeps this view mounted. Let AppKit own the cut
        // so a full draft reload does not erase earlier typing and undo.
        // The final chip still hands its history back to the textarea.
        const { start, end } = event
        if (
          current.enabled &&
          event.version === version &&
          current.copyForCut({ value: loaded.text, start, end, pastes: current.read().pastes })
        )
          host.finishCut(event.version, start, end)
      } else if (event.kind === 'paste') {
        if (!current.enabled || event.version !== version) return
        const { start, end } = event
        const keepsChip = loaded.pastes.some((chip) => chip.end <= start || chip.start >= end)
        current.paste((text, chips = []) => {
          // Removing the last chip hands undo back to the textarea.
          if (!keepsChip && chips !== true && !chips.length) return false
          classifyRevision = chips === true ? crypto.randomUUID() : undefined
          const pastes =
            chips === true ? [{ start: 0, end: text.length, revision: classifyRevision! }] : chips
          host?.insertPaste(event.version, start, end, text, pastes)
          return true
        })
      } else if (event.kind === 'picker') current.key(event.key, false, event.repeat, false)
      else if (event.kind === 'return') current.key('Enter', event.metaKey, event.repeat, false)
      else
        current.key(
          event.kind === 'copy' ? 'c' : event.kind === 'cut' ? 'x' : 'z',
          true,
          false,
          event.kind === 'redo',
        )
    }
  }

  void mount(receive)
    .then((mounted) => {
      if (detached) return mounted.detach()
      host = mounted
      sync()
    })
    .catch(() => {
      if (!detached) fail()
    })

  return {
    owner: props().owner,
    field,
    sync,
    selection() {
      return requested ?? composerSelection(field.value, field)
    },
    get view() {
      return host!.view
    },
    get focused() {
      return focused
    },
    replacePaste(source: DraftPaste, edit: NonNullable<ReturnType<typeof replaceInlinePaste>>) {
      const current = props()
      if (!host || detached || current.input.current !== field) return false
      // Don't replay a stale edit through the textarea fallback.
      if (loading || !loaded || !matches(loaded, current.read())) return true
      const chip = loaded.pastes.find((paste) => paste.revision === source.revision)
      if (!chip || loaded.text.slice(chip.start, chip.end) !== source.text) return true
      if (!edit.pastes.length) return false
      const text = edit.value.slice(chip.start, edit.cursor)
      const next = edit.pastes.find(
        (paste) => paste.start === chip.start && paste.end === edit.cursor,
      )
      if (text && !next) return true
      classifyRevision = next?.revision
      host.replacePaste(
        version,
        source.revision,
        text,
        next?.revision,
        text ? pasteLabel(text) : undefined,
      )
      return true
    },
    request(selection: ComposerSelection) {
      requested = selection
    },
    attach(node: HTMLDivElement | null) {
      container = node
      const { input } = props()
      if (node) input.current = field
      else if (input.current === field) input.current = null
    },
    detach() {
      hidePreview()
      detached = true
      clearTimeout(timer)
      host?.detach()
    },
  }
}

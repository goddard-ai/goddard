import { useEffect, useMemo, useRef, useState, type RefObject } from 'react'
import { createButton } from 'onyxia/pandacss'
import { TextArea } from 'one/ui'
import {
  annotationShortcutBlocked,
  selectedPassage,
  type AnnotationPassage,
  type TranscriptSelection,
} from './transcript-annotation'
import { composerMatcher } from './composer-shortcuts'
import { desktopAnnotationShortcuts } from './desktop-shortcuts.macos'
import { pressedTranscriptPassage, type TranscriptPins } from './transcript-annotation-hit'
import { saveTranscriptPassage } from './plan-annotation-edit'
import type { AgentSession } from '@waku/client'
import styles from './annotation-offer.style'

// With no eligible selection the desktop handler must focus the composer
// even when its global shortcut is different or unbound.
const forwardFocus = new WeakSet<Event>()
export function annotationFocusRequested(event: Event) {
  return forwardFocus.has(event)
}

const Offer = createButton(() => styles.offer)
type Passage = AnnotationPassage
type Anchor = { passage: Passage; left: number; top: number }
export function annotationSelection() {
  return (
    (window as unknown as { getSelection?: () => TranscriptSelection | null }).getSelection?.() ??
    null
  )
}

export function TranscriptAnnotationOffer({
  store,
  task,
  current,
  fail,
  ...props
}: {
  store: TranscriptPins['store']
  task: Pick<AgentSession, 'id' | 'incognito'>
  current: () => boolean
  fail: (message: string | null) => void
  owner: RefObject<HTMLDivElement | null>
  focus: () => void
}) {
  const pins = useMemo(() => ({ store, session: task.id }), [store, task.id])
  function save(passage: Passage, comment: string | null) {
    const report = (cause: unknown) => {
      if (current()) fail(cause instanceof Error ? cause.message : 'Could not save annotation.')
    }
    if (!current()) return fail('The task changed. Select the passage again.')
    try {
      void saveTranscriptPassage(store, task, passage, comment).catch(report)
      fail(null)
    } catch (cause) {
      report(cause)
    }
  }
  return (
    <AnnotationOffer
      {...props}
      pins={pins}
      commit={save}
      remove={(passage) => save(passage, null)}
    />
  )
}

export function AnnotationOffer({
  owner,
  pins,
  markdown = false,
  commit,
  remove,
  focus,
  read,
  clear,
}: {
  owner: RefObject<HTMLDivElement | null>
  pins?: TranscriptPins
  markdown?: boolean
  commit: (passage: Passage, comment: string) => void
  remove?: (passage: Passage) => void
  focus: () => void
  read?: (event: Event, click: { option: boolean } | null) => Passage | null
  clear?: () => void
}) {
  const [offer, setOffer] = useState<Anchor | null>(null)
  const [editor, setEditor] = useState<Anchor | null>(null)
  const [comment, setComment] = useState('')
  const press = useRef<{ target: EventTarget; x: number; y: number; option: boolean } | null>(null)
  const card = useRef<HTMLDivElement>(null)
  const context = read ? 'FileEditorPane' : 'Transcript'
  const focusOwner = useRef(focus)
  focusOwner.current = focus
  const shortcut = useRef<ReturnType<typeof composerMatcher> | null>(null)
  useEffect(() => {
    if (editor) return
    function reset() {
      shortcut.current = composerMatcher(desktopAnnotationShortcuts(context), () =>
        annotationShortcutBlocked(owner.current, document),
      )
    }
    reset()
    document.addEventListener('focusout', reset, true)
    return () => {
      document.removeEventListener('focusout', reset, true)
      shortcut.current = null
    }
  }, [context, editor, owner])
  function open(anchor: Anchor) {
    setComment(anchor.passage.editing?.comment ?? '')
    setEditor(anchor)
    setOffer(null)
    if (clear) clear()
    else annotationSelection()?.removeAllRanges()
  }
  useEffect(() => {
    if (editor) return
    function down(event: Event) {
      const pointer = event as PointerEvent
      press.current =
        pointer.button === 0 &&
        pointer.target &&
        owner.current?.contains(pointer.target as Node) &&
        (!pins || (pointer.target as Element).closest?.('[data-annotation-message]')) &&
        !(pointer.target as Element).closest?.('a, button, input, textarea, [role="button"]')
          ? {
              target: pointer.target,
              x: pointer.clientX,
              y: pointer.clientY,
              option: pointer.altKey,
            }
          : null
    }
    function update(event: Event) {
      const start = press.current
      press.current = null
      const root = owner.current
      if (!root) return
      const transcript = !read
        ? (root.querySelector('[data-annotation-transcript]') as HTMLElement | null)
        : null
      if (transcript) {
        const target = event.type === 'keydown' ? document.activeElement : (event.target as Node)
        if (!transcript.contains(target)) return setOffer(null)
      }
      const pointer = event as PointerEvent
      const released = event.type === 'pointerup' && pointer.button === 0 ? start : null
      const click =
        released &&
        released.target === event.target &&
        Math.abs(released.x - pointer.clientX) <= 4 &&
        Math.abs(released.y - pointer.clientY) <= 4
          ? released
          : null
      let passage: Passage | null = read
        ? read(event, click)
        : transcript && selectedPassage(annotationSelection(), transcript)
      if (!passage && transcript && pins && click) {
        passage = pressedTranscriptPassage(
          pins,
          annotationSelection(),
          click.target as Element,
          click.option,
        )
      }
      if (!passage) return setOffer(null)
      if (event.type === 'pointerup' && transcript && !transcript.contains(document.activeElement))
        transcript.focus()
      const bounds = root.getBoundingClientRect()
      const left = Math.max(
        8,
        Math.min(window.innerWidth - 160, (pointer.clientX ?? bounds.left + 100) - 70),
      )
      const top = Math.max(
        8,
        Math.min(window.innerHeight - 60, (pointer.clientY ?? bounds.top + 60) - 38),
      )
      const anchor = { passage, left, top }
      if (
        event.type === 'keydown' ||
        (passage.editing && (pins || annotationSelection()?.isCollapsed)) ||
        released?.option
      ) {
        event.preventDefault()
        event.stopPropagation()
        open(anchor)
      } else setOffer(anchor)
    }
    function key(event: Event) {
      const e = event as KeyboardEvent
      if (e.key === 'Escape') setOffer(null)
      if (e.defaultPrevented || e.repeat || e.isComposing) return
      const active = document.activeElement
      const root = owner.current
      if (!active || !root?.contains(active)) return
      if (!read && !active.closest('[data-annotation-transcript]')) return
      const match = shortcut.current?.(e, context)
      if (match === 'prefix') {
        e.preventDefault()
        e.stopPropagation()
      } else if (match === 'focus') {
        update(event)
        if (e.defaultPrevented) return
        if (root.closest('dialog, [role="dialog"], [data-employee-chat-panel]')) {
          e.preventDefault()
          e.stopPropagation()
          focusOwner.current()
        } else forwardFocus.add(event)
      }
    }
    const hide = () => setOffer(null)
    if (pins || markdown) document.addEventListener('pointerdown', down, true)
    document.addEventListener('pointerup', update)
    document.addEventListener('keydown', key, true)
    document.addEventListener('scroll', hide, true)
    return () => {
      document.removeEventListener('pointerdown', down, true)
      document.removeEventListener('pointerup', update)
      document.removeEventListener('keydown', key, true)
      document.removeEventListener('scroll', hide, true)
    }
  }, [editor, owner, read, clear, pins, markdown])
  useEffect(() => {
    if (!editor) return
    const outside = (event: Event) => {
      if (card.current?.contains(event.target as Node)) return
      // Interacting with a modal must not submit an editor underneath it.
      const dialog = (event.target as Element | null)?.closest?.('dialog, [role="dialog"]')
      if (dialog && !dialog.contains(owner.current)) return
      commit(editor.passage, comment)
      setEditor(null)
    }
    document.addEventListener('pointerdown', outside, true)
    return () => document.removeEventListener('pointerdown', outside, true)
  }, [editor, comment, commit, owner])
  if (editor)
    return (
      <div
        ref={card}
        className={styles.editor}
        style={{
          left: Math.max(8, Math.min(window.innerWidth - 288, editor.left)),
          top: editor.top,
        }}
      >
        <TextArea
          autoFocus
          aria-label="Annotation comment"
          className={styles.input}
          value={comment}
          placeholder="Add an optional comment..."
          onValueChange={setComment}
          onKeyDown={(event) => {
            if (
              event.key !== 'Escape' &&
              (event.key !== 'Enter' || event.shiftKey || event.isComposing)
            )
              return
            event.preventDefault()
            event.stopPropagation()
            if (event.key === 'Enter') commit(editor.passage, comment)
            setEditor(null)
            focus()
          }}
        />
        <button
          type="button"
          aria-label="Remove annotation"
          onClick={() => {
            if (editor.passage.editing) remove?.(editor.passage)
            setEditor(null)
            focus()
          }}
        >
          <svg
            width="14"
            height="14"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            strokeWidth="2"
            aria-hidden="true"
          >
            <path d="M3 6h18M9 6V3h6v3M5 6l1 15h12l1-15M10 10v7m4-7v7" />
          </svg>
        </button>
      </div>
    )
  if (!offer) return null
  return (
    <Offer
      type="button"
      style={{ left: offer.left, top: offer.top }}
      onPointerDown={(event) => event.preventDefault()}
      onPointerUp={(event) => event.stopPropagation()}
      onClick={() => open(offer)}
    >
      <svg
        width="12"
        height="12"
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        strokeWidth="2"
        aria-hidden="true"
      >
        <path d="M12 4H4v16h16v-8M9 15l4-1 9-9-3-3-9 9z" />
      </svg>
      Add to chat <span className={styles.hint}>⌘L</span>
    </Offer>
  )
}

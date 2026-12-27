import { Input } from 'one/ui'
import { DesktopLanguage, desktopText, findStatus } from './desktop-language'
import { createButton } from 'onyxia/pandacss'
import {
  useContext,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type RefObject,
} from 'react'
import {
  scanFileMatches,
  fileMatchAtOrAfter,
  replaceFileMatches,
  replaceAllFileMatches,
  type FileMatch,
} from './file-search'
import { revealEditorRange } from './file-editor-view'
import { FileFindIcon } from './file-find-icons'
import {
  findFileRegexInBackground,
  replaceFileRegexInBackground,
} from './file-regex-worker'
import styles from './file-find.style'
import type { FileFindMemory } from './file-find-memory'
import { fileFindOptionShortcut } from './file-find-shortcut'

const Button = createButton(styles.button)

type Scan = {
  target: string
  text: string
  query: string
  matchCase: boolean
  wholeWord: boolean
  regex: boolean
  error: string | null
  matches: FileMatch[]
  limited: boolean
}

export function FileFind({
  text,
  targetKey,
  ready,
  editable,
  field,
  seed,
  memory,
  focusRequest,
  replaceRequest,
  edit,
  getSnapshot,
  close,
}: {
  text: string
  targetKey: string
  ready: boolean
  editable: boolean
  field: RefObject<HTMLTextAreaElement | null>
  seed: string
  memory: FileFindMemory
  focusRequest: number
  replaceRequest: number
  edit: (text: string) => void
  getSnapshot: () => object
  close: () => void
}) {
  const locale = useContext(DesktopLanguage)
  const input = useRef<HTMLInputElement>(null)
  const bar = useRef<HTMLDivElement>(null)
  const [query, setQuery] = useState(seed || memory.query)
  const [replacement, setReplacement] = useState(memory.replacement)
  const [replacing, setReplacing] = useState(false)
  const [replaceError, setReplaceError] = useState<string | null>(null)
  const operation = useRef(0)
  const alive = useRef(false)
  function cancelReplacement() {
    operation.current++
    setReplacing(false)
    setReplaceError(null)
  }
  function toggleOption(option: 'case' | 'word' | 'regex') {
    cancelReplacement()
    if (option === 'case') setMatchCase((value) => !value)
    else if (option === 'word') setWholeWord((value) => !value)
    else setUseRegex((value) => !value)
  }
  useLayoutEffect(() => {
    alive.current = true
    return () => {
      alive.current = false
      operation.current++
    }
  }, [])
  const [replaceOpen, setReplaceOpen] = useState(memory.replaceOpen)
  const [matchCase, setMatchCase] = useState(memory.matchCase)
  const [wholeWord, setWholeWord] = useState(memory.wholeWord)
  const [useRegex, setUseRegex] = useState(memory.useRegex)
  useLayoutEffect(() => {
    Object.assign(memory, { query, replacement, replaceOpen, matchCase, wholeWord, useRegex })
  }, [memory, query, replacement, replaceOpen, matchCase, wholeWord, useRegex])
  const regexTail = useRef<Promise<void>>(Promise.resolve())
  const previousScan = useRef<Scan | null>(null)
  const selectedStart = useRef(0)
  const revealScan = useRef<Scan | null>(null)
  const replaceAnchor = useRef<{
    target: string
    text: string
    offset: number
  } | null>(null)
  useLayoutEffect(() => {
    operation.current++
    replaceAnchor.current = null
    setReplacing(false)
    setReplaceError(null)
  }, [targetKey])
  const [scan, setScan] = useState<Scan>({
    target: '',
    text: '',
    query: '',
    matchCase: false,
    wholeWord: false,
    regex: false,
    error: null,
    matches: [],
    limited: false,
  })
  const [index, setIndex] = useState(0)
  const valid =
    ready &&
    scan.target === targetKey &&
    scan.text === text &&
    scan.query === query &&
    scan.matchCase === matchCase &&
    scan.wholeWord === wholeWord &&
    scan.regex === useRegex
  const matches = valid ? scan.matches : []
  const selected = matches[Math.min(index, Math.max(0, matches.length - 1))]

  useEffect(() => {
    if (seed) {
      cancelReplacement()
      setQuery(seed)
    }
    input.current?.focus()
    input.current?.select()
  }, [focusRequest])
  useEffect(() => {
    if (replaceRequest && editable) setReplaceOpen(true)
  }, [replaceRequest])
  useEffect(() => {
    if (!ready) return
    let active = true
    const timer = setTimeout(() => {
      const input = { text, query, matchCase, wholeWord }
      let work: Promise<{ matches: FileMatch[]; limited: boolean } | null>
      if (useRegex) {
        work = regexTail.current.then(() =>
          active ? findFileRegexInBackground(input) : null,
        )
        regexTail.current = work.then(
          () => {},
          () => {},
        )
      } else
        work = scanFileMatches(
          text,
          query,
          { matchCase, wholeWord },
          () => active,
        )
      void work
        .then((result) => {
          if (!active || !result) return
          const previous = previousScan.current
          const targetChanged =
            previous !== null && previous.target !== targetKey
          const queryChanged =
            !previous ||
            previous.query !== query ||
            previous.matchCase !== matchCase ||
            previous.wholeWord !== wholeWord ||
            previous.regex !== useRegex
          const replacement = replaceAnchor.current
          const afterReplacement =
            replacement?.target === targetKey && replacement.text === text
          replaceAnchor.current = null
          const anchor = targetChanged
            ? 0
            : afterReplacement
              ? replacement.offset
              : queryChanged
                ? (field.current?.selectionStart ?? 0)
                : selectedStart.current
          const nextIndex = fileMatchAtOrAfter(result.matches, anchor)
          const next: Scan = {
            target: targetKey,
            text,
            query,
            matchCase,
            wholeWord,
            regex: useRegex,
            error: null,
            ...result,
          }
          previousScan.current = next
          selectedStart.current = result.matches[nextIndex]?.start ?? 0
          revealScan.current =
            !targetChanged && (queryChanged || afterReplacement) ? next : null
          setScan(next)
          setIndex(nextIndex)
        })
        .catch((cause) => {
          if (!active) return
          setScan({
            target: targetKey,
            text,
            query,
            matchCase,
            wholeWord,
            regex: useRegex,
            matches: [],
            limited: false,
            error:
              cause instanceof Error
                ? cause.message
                : 'Could not search the file.',
          })
        })
    }, 60)
    return () => {
      active = false
      clearTimeout(timer)
    }
  }, [targetKey, ready, text, query, matchCase, wholeWord, useRegex])

  function reveal(match: FileMatch | undefined) {
    if (!match) return
    if (!field.current) return
    revealEditorRange(field.current, match.start, match.end)
  }
  function move(step: number) {
    if (!matches.length) return
    const next =
      (Math.min(index, matches.length - 1) + step + matches.length) %
      matches.length
    setIndex(next)
    selectedStart.current = matches[next]?.start ?? 0
    reveal(matches[next])
  }
  useEffect(() => {
    if (valid && revealScan.current === scan) {
      revealScan.current = null
      if (
        document.activeElement &&
        bar.current?.contains(document.activeElement)
      )
        reveal(selected)
    }
  }, [scan])
  useEffect(() => {
    const navigate = (raw: Event) => {
      const event = raw as unknown as KeyboardEvent
      if (event.target !== field.current || event.defaultPrevented || event.isComposing) return
      if (event.key === 'Escape' && !event.metaKey && !event.ctrlKey && !event.altKey &&
          !event.shiftKey) {
        event.preventDefault()
        event.stopPropagation()
        close()
        return
      }
      const option = fileFindOptionShortcut(event)
      if (option) {
        event.preventDefault()
        event.stopPropagation()
        toggleOption(option)
        return
      }
      if (
        !event.metaKey ||
        event.altKey ||
        event.ctrlKey ||
        event.key.toLowerCase() !== 'g'
      )
        return
      event.preventDefault()
      event.stopPropagation()
      move(event.shiftKey ? -1 : 1)
    }
    document.addEventListener('keydown', navigate)
    return () => document.removeEventListener('keydown', navigate)
  }, [scan, index, text, close])

  function replaceOne() {
    if (
      !editable ||
      replacing ||
      !selected ||
      !valid ||
      field.current?.value !== text
    )
      return
    if (useRegex) {
      void replaceRegex(selected)
      return
    }
    const next = replaceFileMatches(text, [selected], replacement)
    if (next === text) {
      move(1)
      return
    }
    replaceAnchor.current = {
      target: targetKey,
      text: next,
      offset: selected.start + replacement.length,
    }
    edit(next)
  }
  async function replaceRegex(only?: FileMatch) {
    const request = ++operation.current
    const snapshot = getSnapshot()
    const current = () =>
      alive.current &&
      operation.current === request &&
      field.current?.value === text &&
      getSnapshot() === snapshot
    setReplacing(true)
    setReplaceError(null)
    try {
      const result = await replaceFileRegexInBackground({
        text,
        query,
        matchCase,
        wholeWord,
        replacement,
        ...(only ? { only } : {}),
      })
      if (current() && result.count) {
        if (result.text === text) {
          if (only) move(1)
          return
        }
        if (only) {
          const inserted =
            result.text.length - (text.length - (only.end - only.start))
          replaceAnchor.current = {
            target: targetKey,
            text: result.text,
            offset: only.start + inserted,
          }
        }
        edit(result.text)
        if (!only) setIndex(0)
      }
    } catch (cause) {
      if (current())
        setReplaceError(
          cause instanceof Error ? cause.message : 'Could not replace matches.',
        )
    } finally {
      if (alive.current && operation.current === request) setReplacing(false)
    }
  }
  async function replaceAll() {
    if (
      !editable ||
      replacing ||
      !matches.length ||
      !valid ||
      field.current?.value !== text
    )
      return
    if (useRegex) {
      await replaceRegex()
      return
    }
    const request = ++operation.current
    const snapshot = getSnapshot()
    const current = () =>
      alive.current &&
      operation.current === request &&
      field.current?.value === text &&
      getSnapshot() === snapshot
    setReplacing(true)
    setReplaceError(null)
    try {
      const result = await replaceAllFileMatches(
        text,
        query,
        { matchCase, wholeWord },
        replacement,
        current,
      )
      if (result && current()) {
        edit(result.text)
        setIndex(0)
      }
    } catch (cause) {
      if (current())
        setReplaceError(
          cause instanceof Error ? cause.message : 'Could not replace matches.',
        )
    } finally {
      if (alive.current && operation.current === request) setReplacing(false)
    }
  }
  const count = replacing
    ? 'Replacing…'
    : replaceError ||
      (query && valid && scan.error
        ? scan.error === 'Invalid regular expression.'
          ? desktopText(locale, 'find.bad_pattern')
          : scan.error
        : findStatus(locale, query, valid ? {
            current: Math.min(index, matches.length - 1),
            total: matches.length,
            limited: scan.limited,
          } : undefined))
  return (
    <div
      ref={bar}
      className={styles.bar}
      role="search"
      aria-label="Find in file"
      onKeyDown={(event) => {
        if (event.nativeEvent.isComposing) return
        const option = fileFindOptionShortcut(event.nativeEvent)
        if (event.key === 'Escape') {
          event.preventDefault()
          event.stopPropagation()
          close()
        } else if (
          event.metaKey &&
          !event.altKey &&
          !event.ctrlKey &&
          event.key.toLowerCase() === 'g'
        ) {
          event.preventDefault()
          event.stopPropagation()
          move(event.shiftKey ? -1 : 1)
        } else if (option) {
          event.preventDefault()
          event.stopPropagation()
          toggleOption(option)
        } else if (
          event.metaKey &&
          event.altKey &&
          !event.ctrlKey &&
          event.key === 'Enter'
        ) {
          event.preventDefault()
          event.stopPropagation()
          void replaceAll()
        } else if (event.key === 'Enter' && event.target === input.current) {
          event.preventDefault()
          event.stopPropagation()
          move(event.shiftKey ? -1 : 1)
        } else if (
          event.metaKey &&
          !event.ctrlKey &&
          event.key.toLowerCase() === 'f'
        ) {
          event.preventDefault()
          event.stopPropagation()
          if (event.altKey && editable) setReplaceOpen(true)
          input.current?.focus()
          input.current?.select()
        }
      }}
    >
      <Button
        type="button"
        aria-label={desktopText(locale, 'find.toggle_replace')}
        aria-expanded={replaceOpen}
        disabled={!editable}
        onClick={() => setReplaceOpen(!replaceOpen)}
      >
        <FileFindIcon name={replaceOpen ? 'expand' : 'right'} />
      </Button>
      <div className={styles.rows}>
        <div className={styles.row}>
          <div className={styles.inputBox}>
            <Input
              ref={input}
              className={styles.input}
              aria-label={desktopText(locale, 'input.find')}
              placeholder={desktopText(locale, 'input.find')}
              value={query}
              onValueChange={(value) => {
                cancelReplacement()
                setQuery(value)
                setIndex(0)
              }}
            />
            <Button
              type="button"
              aria-label={desktopText(locale, 'find.match_case', { shortcut: '⌥⌘C' })}
              aria-pressed={matchCase}
              onClick={() => {
                cancelReplacement()
                setMatchCase(!matchCase)
                setIndex(0)
              }}
            >
              <FileFindIcon name="case" />
            </Button>
            <Button
              type="button"
              aria-label={desktopText(locale, 'find.match_whole_word', { shortcut: '⌥⌘W' })}
              aria-pressed={wholeWord}
              onClick={() => {
                cancelReplacement()
                setWholeWord(!wholeWord)
                setIndex(0)
              }}
            >
              <FileFindIcon name="word" />
            </Button>
            <Button
              type="button"
              aria-label={desktopText(locale, 'find.use_regex', { shortcut: '⌥⌘R' })}
              aria-pressed={useRegex}
              onClick={() => {
                cancelReplacement()
                setUseRegex(!useRegex)
                setIndex(0)
              }}
            >
              <FileFindIcon name="regex" />
            </Button>
          </div>
          <span className={styles.count} role="status">
            {count}
          </span>
          <Button
            type="button"
            aria-label={desktopText(locale, 'find.previous_match')}
            disabled={!matches.length}
            onClick={() => move(-1)}
          >
            <FileFindIcon name="up" />
          </Button>
          <Button
            type="button"
            aria-label={desktopText(locale, 'find.next_match')}
            disabled={!matches.length}
            onClick={() => move(1)}
          >
            <FileFindIcon name="down" />
          </Button>
          <span className={styles.spacer} />
          <Button type="button" aria-label={desktopText(locale, 'find.close')} onClick={close}>
            <FileFindIcon name="close" />
          </Button>
        </div>
        {editable && replaceOpen && (
          <div className={styles.row}>
            <div className={styles.inputBox}>
              <Input
                className={styles.input}
                aria-label={desktopText(locale, 'input.replace')}
                placeholder={desktopText(locale, 'input.replace')}
                value={replacement}
                onValueChange={(value) => {
                  cancelReplacement()
                  setReplacement(value)
                }}
                onKeyDown={(event) => {
                  if (event.key === 'Enter' && !event.nativeEvent.isComposing) {
                    event.preventDefault()
                    event.stopPropagation()
                    replaceOne()
                  }
                }}
              />
            </div>
            <Button
              type="button"
              aria-label={desktopText(locale, 'find.replace')}
              disabled={!selected || replacing}
              onClick={replaceOne}
            >
              <FileFindIcon name="replace" />
            </Button>
            <Button
              type="button"
              aria-label={desktopText(locale, 'find.replace_all', { shortcut: '⌥⌘Enter' })}
              disabled={!matches.length || replacing}
              onClick={() => void replaceAll()}
            >
              <FileFindIcon name="all" />
            </Button>
          </div>
        )}
      </div>
    </div>
  )
}

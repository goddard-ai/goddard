import { Input } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import {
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
import { FileFindIcon } from './file-find-icons'
import {
  findFileRegexInBackground,
  replaceFileRegexInBackground,
} from './file-regex-worker'
import styles from './file-find.style'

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

export type FileFindMemory = {
  query: string
  replacement: string
  replaceOpen: boolean
  matchCase: boolean
  wholeWord: boolean
  useRegex: boolean
}

export function emptyFileFindMemory(): FileFindMemory {
  return {
    query: '',
    replacement: '',
    replaceOpen: false,
    matchCase: false,
    wholeWord: false,
    useRegex: false,
  }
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
    const element = field.current
    element.setSelectionRange(match.start, match.end)
    const line = text.slice(0, match.start).split('\n').length - 1
    const height = Number.parseFloat(getComputedStyle(element).lineHeight) || 16
    element.scrollTop = Math.max(0, line * height - element.clientHeight / 2)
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
      if (
        event.target !== field.current ||
        event.isComposing ||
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
  }, [scan, index, text])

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
      (!query
        ? ''
        : !valid
          ? 'Searching…'
          : scan.error
            ? scan.error
            : !matches.length
              ? 'No results'
              : `${Math.min(index, matches.length - 1) + 1} of ${matches.length}${scan.limited ? '+' : ''}`)
  return (
    <div
      ref={bar}
      className={styles.bar}
      role="search"
      aria-label="Find in file"
      onKeyDown={(event) => {
        if (event.nativeEvent.isComposing) return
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
        } else if (
          event.metaKey &&
          event.altKey &&
          !event.ctrlKey &&
          event.key.toLowerCase() === 'c'
        ) {
          event.preventDefault()
          event.stopPropagation()
          cancelReplacement()
          setMatchCase(!matchCase)
        } else if (
          event.metaKey &&
          event.altKey &&
          !event.ctrlKey &&
          event.key.toLowerCase() === 'w'
        ) {
          event.preventDefault()
          event.stopPropagation()
          cancelReplacement()
          setWholeWord(!wholeWord)
        } else if (
          event.metaKey &&
          event.altKey &&
          !event.ctrlKey &&
          event.key.toLowerCase() === 'r'
        ) {
          event.preventDefault()
          event.stopPropagation()
          cancelReplacement()
          setUseRegex(!useRegex)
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
        aria-label="Toggle replace"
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
              aria-label="Find"
              placeholder="Find"
              value={query}
              onValueChange={(value) => {
                cancelReplacement()
                setQuery(value)
                setIndex(0)
              }}
            />
            <Button
              type="button"
              aria-label="Match case"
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
              aria-label="Match whole word"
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
              aria-label="Use regular expression"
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
            aria-label="Previous match"
            disabled={!matches.length}
            onClick={() => move(-1)}
          >
            <FileFindIcon name="up" />
          </Button>
          <Button
            type="button"
            aria-label="Next match"
            disabled={!matches.length}
            onClick={() => move(1)}
          >
            <FileFindIcon name="down" />
          </Button>
          <span className={styles.spacer} />
          <Button type="button" aria-label="Close search" onClick={close}>
            <FileFindIcon name="close" />
          </Button>
        </div>
        {editable && replaceOpen && (
          <div className={styles.row}>
            <div className={styles.inputBox}>
              <Input
                className={styles.input}
                aria-label="Replace"
                placeholder="Replace"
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
              aria-label="Replace match"
              disabled={!selected || replacing}
              onClick={replaceOne}
            >
              <FileFindIcon name="replace" />
            </Button>
            <Button
              type="button"
              aria-label="Replace all matches"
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

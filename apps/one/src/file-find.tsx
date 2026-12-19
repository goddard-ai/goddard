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
  editable,
  field,
  seed,
  focusRequest,
  replaceRequest,
  edit,
  getSnapshot,
  close,
}: {
  text: string
  editable: boolean
  field: RefObject<HTMLTextAreaElement | null>
  seed: string
  focusRequest: number
  replaceRequest: number
  edit: (text: string) => void
  getSnapshot: () => object
  close: () => void
}) {
  const input = useRef<HTMLInputElement>(null)
  const [query, setQuery] = useState(seed)
  const [replacement, setReplacement] = useState('')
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
  const [replaceOpen, setReplaceOpen] = useState(false)
  const [matchCase, setMatchCase] = useState(false)
  const [wholeWord, setWholeWord] = useState(false)
  const [useRegex, setUseRegex] = useState(false)
  const regexTail = useRef<Promise<void>>(Promise.resolve())
  const [scan, setScan] = useState<Scan>({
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
          setScan({
            text,
            query,
            matchCase,
            wholeWord,
            regex: useRegex,
            error: null,
            ...result,
          })
          setIndex((current) =>
            Math.min(current, Math.max(0, result.matches.length - 1)),
          )
        })
        .catch((cause) => {
          if (!active) return
          setScan({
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
  }, [text, query, matchCase, wholeWord, useRegex])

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
    reveal(matches[next])
  }
  useEffect(() => {
    if (valid && document.activeElement === input.current) reveal(selected)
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
    edit(replaceFileMatches(text, [selected], replacement))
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

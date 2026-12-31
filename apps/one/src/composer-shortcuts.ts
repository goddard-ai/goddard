export const keybindingsLimit = 1 << 20

function stroke(parts: unknown) {
  if (!Array.isArray(parts) || !parts.length || parts.some((part) => typeof part !== 'string'))
    return null
  const key = parts.at(-1)
  const modifiers = parts.slice(0, -1)
  if (
    !key ||
    modifiers.some((part) => !['ctrl', 'alt', 'cmd', 'secondary', 'shift', 'fn'].includes(part))
  )
    return null
  return {
    key: key.toLowerCase() as string,
    platform: modifiers.includes('cmd') || modifiers.includes('secondary'),
    control: modifiers.includes('ctrl'),
    alt: modifiers.includes('alt'),
    shift: modifiers.includes('shift'),
    function: modifiers.includes('fn'),
  }
}

export type Stroke = NonNullable<ReturnType<typeof stroke>>

export type AnnotationContext = 'Transcript' | 'FileEditorPane'

export function composerShortcuts(
  bytes?: ArrayBuffer,
  context?: 'WireframePreview' | 'Terminal',
): Stroke[][] {
  return resolveShortcut(bytes, 'workspace.focus_composer', context ?? '', '')
}

export function accessShortcuts(bytes?: ArrayBuffer, context: '' | 'Terminal' = '') {
  const resolve = shortcutResolver(bytes)
  return {
    controls: resolve('workspace.toggle_runtime_mode_picker', context, '', ['secondary', '.']),
    environment: resolve('workspace.toggle_environment', context, '', ['secondary', 'shift', '.']),
  }
}

export function modelPickerShortcuts(bytes?: ArrayBuffer, context: '' | 'Terminal' = '') {
  return resolveShortcut(bytes, 'workspace.toggle_model_picker', context, '', ['secondary', '/'])
}

export function annotationShortcuts(bytes: ArrayBuffer | undefined, context: AnnotationContext) {
  return resolveShortcut(bytes, 'workspace.add_to_chat', context, 'Transcript || FileEditorPane')
}

export function resolveShortcut(
  bytes: ArrayBuffer | undefined,
  command: string,
  context?: string,
  catalogContext?: string,
  defaultKeys = ['secondary', 'l'],
): Stroke[][] {
  return shortcutResolver(bytes)(command, context, catalogContext, defaultKeys)
}

// Parse and validate once when loading a whole group of catalog entries.
export function shortcutResolver(bytes?: ArrayBuffer) {
  const commands = new Map<string, Record<string, unknown>[]>()
  if (bytes && bytes.byteLength <= keybindingsLimit) {
    try {
      const file = JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(bytes))
      if (
        [undefined, 0, 1].includes(file.schema_version) &&
        Array.isArray(file.overrides) &&
        file.overrides.length <= 5000
      ) {
        for (const item of file.overrides) {
          if (
            typeof item?.command_id !== 'string' ||
            !['add', 'replace', 'unbind'].includes(item.operation)
          ) {
            commands.clear()
            break
          }
          const rows = commands.get(item.command_id) ?? []
          rows.push(item)
          commands.set(item.command_id, rows)
        }
      }
    } catch {
      // Corrupt files fall back to the built-in catalog.
    }
  }
  return (
    command: string,
    context: string | undefined,
    catalogContext: string | undefined,
    defaultKeys: string[] | string[][],
  ): Stroke[][] => {
    const defaults = Array.isArray(defaultKeys[0])
      ? defaultKeys.map((keys) => [stroke(keys)!])
      : defaultKeys.length
        ? [[stroke(defaultKeys)!]]
        : []
    const replacements: Stroke[][] = []
    const additions: Stroke[][] = []
    let suppressed = false
    for (const item of commands.get(command) ?? []) {
      const platforms = item.platforms === undefined ? ['all'] : item.platforms
      if (!Array.isArray(platforms) || !platforms.some((p) => p === 'macos' || p === 'all'))
        continue
      // Replace and unbind target the catalog row. Add can also name a single pane.
      if (
        item.context != null &&
        item.context !== catalogContext &&
        (item.operation !== 'add' || item.context !== context)
      )
        continue
      if (item.semantics !== undefined && item.semantics !== 'logical') continue
      if (item.operation === 'unbind') {
        suppressed = true
        continue
      }
      if (!Array.isArray(item.sequence) || !item.sequence.length || item.sequence.length > 3)
        continue
      const sequence = item.sequence.map(stroke) as (Stroke | null)[]
      if (!sequence.every((part): part is Stroke => !!part)) continue
      if (item.operation === 'add') additions.push(sequence)
      else {
        suppressed = true
        replacements.push(sequence)
      }
    }
    return [...(suppressed ? replacements : defaults), ...additions]
  }
}

const namedKeys = new Map([
  [' ', 'space'],
  ['arrowup', 'up'],
  ['arrowdown', 'down'],
  ['arrowleft', 'left'],
  ['arrowright', 'right'],
])

export type ShortcutKey = Pick<
  KeyboardEvent,
  'key' | 'metaKey' | 'ctrlKey' | 'altKey' | 'shiftKey'
> &
  Partial<Pick<KeyboardEvent, 'getModifierState'>>

// macOS Option can produce a dead key or a symbol such as π instead of P.
// Read modifier fields explicitly because native KeyboardEvent fields aren't enumerable.
export function optionLetter(
  event: ShortcutKey & {
    code?: string
    repeat?: boolean
    defaultPrevented?: boolean
  },
) {
  if (!event.altKey || !event.code || !/^Key[A-Z]$/.test(event.code)) return event
  return {
    key: event.code.slice(3),
    metaKey: event.metaKey,
    ctrlKey: event.ctrlKey,
    altKey: true,
    shiftKey: event.shiftKey,
    repeat: event.repeat,
    defaultPrevented: event.defaultPrevented,
    getModifierState: event.getModifierState?.bind(event),
  }
}

export function matchesStroke(part: Stroke, event: ShortcutKey) {
  const key = event.key.toLowerCase()
  return (
    (part.key === (namedKeys.get(key) ?? key) ||
      (key === '+' && event.shiftKey && part.key === '=')) &&
    part.platform === event.metaKey &&
    part.control === event.ctrlKey &&
    part.alt === event.altKey &&
    part.shift === event.shiftKey &&
    (!part.function || event.getModifierState?.('Fn'))
  )
}

export function composerMatcher(bindings: Stroke[][], blocked?: () => boolean) {
  let remaining = bindings
  let deadline = 0
  let owner = ''
  return (event: KeyboardEvent, scope: string, now = Date.now()) => {
    const key = event.key.toLowerCase()
    if (['alt', 'control', 'meta', 'shift'].includes(key)) return
    const normalized = optionLetter(event)
    const matches = ([part]: Stroke[]) => matchesStroke(part!, normalized)
    const candidates = owner === scope && now < deadline ? remaining : bindings
    let next = candidates.filter(matches)
    if (!next.length && candidates !== bindings) next = bindings.filter(matches)
    remaining = bindings
    if (!next.length || blocked?.()) return
    if (next.some((sequence) => sequence.length === 1)) return 'focus'
    remaining = next.map((sequence) => sequence.slice(1))
    owner = scope
    deadline = now + 1000
    return 'prefix'
  }
}

import { NSScrollView } from 'one/macos/AppKit'
import { Bundle, NotificationCenter, ProcessInfo } from 'one/macos/Foundation'
import { isPackagedPreview } from './desktop-directory.macos'
import {
  composerEditorBindings,
  composerEditorLoad,
  composerPastePayload,
  type ComposerEditorEvent,
} from './composer-editor'
import type { ComposerSelection } from './composer-edit-history'

// The caller owns the AppKitView and must detach on task or host change.
// Wait for the plug-in to acknowledge this specific view before exposing it.
export async function mountComposerEditor(receive: (event: ComposerEditorEvent) => void) {
  const path = isPackagedPreview()
    ? Bundle.main.builtInPlugInsPath + '/ComposerTextView.bundle'
    : ProcessInfo.processInfo.environment.GODDARD_ONE_COMPOSER
  const plugin = path && Bundle.initPath(path)
  if (!plugin) throw new Error('The composer editor is unavailable.')
  if (!plugin.isLoaded) plugin.loadAndReturnError()
  const view = await NSScrollView.initFrame({ x: 0, y: 0, width: 480, height: 56 })
  const token = crypto.randomUUID()
  const center = NotificationCenter.default
  let detached = false
  const command = (data: object) => {
    if (!detached) center.postNameObject('GoddardComposerCommand.' + token, JSON.stringify(data))
  }
  let mounted!: () => void
  const ready = new Promise<void>((resolve) => {
    mounted = resolve
  })
  let current: Extract<ComposerEditorEvent, { draft: unknown }> | undefined
  const observer = center.addObserver('GoddardComposerEvent.' + token, null, null, (note) => {
    if (detached || typeof note.object !== 'string') return
    const event: ComposerEditorEvent = JSON.parse(note.object)
    if (event.kind === 'mounted') return mounted()
    if ('draft' in event) current = event
    if (
      current &&
      current.version === event.version &&
      (event.kind === 'selection' || event.kind === 'changed' || event.kind === 'conflict')
    ) {
      const { start, end } = event.kind === 'selection' ? event : current.draft
      const bindings = composerEditorBindings(current.draft.text, start, end, current.draft.pastes)
      command({ kind: 'bindings', version: event.version, bindings })
    }
    receive(event)
  })
  function detach() {
    if (detached) return
    center.removeObserver(observer)
    command({ kind: 'detach' })
    detached = true
  }
  let timer: ReturnType<typeof setTimeout> | undefined
  try {
    center.postNameObjectUserInfo('GoddardComposerMount', view, new Map([['token', token]]))
    await Promise.race([
      ready,
      new Promise<never>((_, reject) => {
        timer = setTimeout(() => reject(new Error('The composer editor did not mount.')), 3000)
      }),
    ])
  } catch (error) {
    detach()
    throw error
  } finally {
    clearTimeout(timer)
  }
  return {
    view,
    detach,
    load(
      version: number,
      selection: ComposerSelection,
      label: string,
      editable: boolean,
      canEditPaste: boolean,
    ) {
      command(composerEditorLoad(version, selection, label, editable, canEditPaste))
    },
    relabel(revision: string, category: string, label: string) {
      command({ kind: 'relabel', revision, category, label })
    },
    insertPaste(
      version: number,
      start: number,
      end: number,
      text: string,
      pastes: Parameters<typeof composerPastePayload>[1],
    ) {
      command({ kind: 'insertPaste', version, start, end, ...composerPastePayload(text, pastes) })
    },
    replacePaste(
      version: number,
      revision: string,
      text: string,
      nextRevision?: string,
      label?: string,
    ) {
      command({ kind: 'replacePaste', version, revision, text, nextRevision, label })
    },
    finishCut(version: number, start: number, end: number) {
      command({ kind: 'finishCut', version, start, end })
    },
    select(version: number, start: number, end: number) {
      command({ kind: 'select', version, start, end })
    },
    picker(visible: boolean) {
      command({ kind: 'picker', visible })
    },
    focus(version: number) {
      command({ kind: 'focus', version })
    },
  }
}

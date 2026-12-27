import { useEffect, useState } from 'react'
import { useSnapshot } from 'onyxia/valtio'
import { createOpenPreference, preferredWorkspaceApp } from './workspace-open-preference'
import { daemonSettingsDirectory } from './desktop-directory.macos'
import { preferredFileApp, editorLineURL } from './git-editor'
import { NSBitmapImageRep, NSWorkspace, NSWorkspace_OpenConfiguration } from 'one/macos/AppKit'
import { FileManager, NSURL } from 'one/macos/Foundation'

export type WorkspaceOpenApp = {
  id: string
  label: string
  url: string
  icon: string
}

// Keep the order and bundle identifiers aligned with the desktop app's catalog.
const catalog: [string, string, string[]][] = [
  ['vscode', 'VS Code', ['com.microsoft.VSCode']],
  ['cursor', 'Cursor', ['com.todesktop.230313mzl4w4u92']],
  ['zed', 'Zed', ['dev.zed.Zed', 'dev.zed.Zed-Preview']],
  ['devin', 'Devin', ['com.exafunction.windsurf']],
  ['finder', 'Finder', ['com.apple.finder']],
  ['terminal', 'Terminal', ['com.apple.Terminal']],
  ['termy', 'Termy', ['com.lassevestergaard.termy']],
  ['iterm2', 'iTerm2', ['com.googlecode.iterm2']],
  ['kitty', 'Kitty', ['net.kovidgoyal.kitty']],
  ['ghostty', 'Ghostty', ['com.mitchellh.ghostty']],
  ['warp', 'Warp', ['dev.warp.Warp-Stable', 'dev.warp.Warp']],
  ['xcode', 'Xcode', ['com.apple.dt.Xcode']],
  ['android-studio', 'Android Studio', ['com.google.android.studio']],
]

function preferredAppId(): string | null {
  const files = FileManager.default
  const directory = daemonSettingsDirectory()
  if (!directory) return null
  const primary = `${directory}/app.json`
  const path = files.fileExistsAtPath(primary) ? primary : `${directory}/settings.json`
  try {
    const data = files.contents(path)
    if (!data) return null
    const value: unknown = JSON.parse(new TextDecoder().decode(data))
    if (
      value &&
      typeof value === 'object' &&
      'open_in_app' in value &&
      typeof value.open_in_app === 'string'
    )
      return value.open_in_app
  } catch {
    /* Keep the same Finder fallback if preferences cannot be read. */
  }
  return null
}

function applicationIcon(path: string) {
  const tiff = NSWorkspace.shared.iconForFile(path).tiffRepresentation
  const bitmap = tiff && NSBitmapImageRep.initData(tiff)
  const png = bitmap?.representation('png', new Map())
  if (!png) return null
  let bytes = ''
  for (const byte of new Uint8Array(png)) bytes += String.fromCharCode(byte)
  return `data:image/png;base64,${btoa(bytes)}`
}

export function bundleIcon(bundleId: string) {
  const url = NSWorkspace.shared.urlForApplicationWithBundleIdentifier(bundleId)
  const path = url && NSURL.initString(url)?.path
  return path ? applicationIcon(path) : null
}

const preference = createOpenPreference(
  () => daemonSettingsDirectory() ?? 'preview',
  () => localStorage,
  preferredAppId,
)

let installedApps: WorkspaceOpenApp[] | undefined
function detectWorkspaceOpenApps() {
  if (installedApps) return installedApps
  const workspace = NSWorkspace.shared
  const apps = catalog.flatMap(([id, label, bundles]) => {
    for (const bundle of bundles) {
      const url = workspace.urlForApplicationWithBundleIdentifier(bundle)
      const path = url && NSURL.initString(url)?.path
      if (!url || !path) continue
      const icon = applicationIcon(path)
      if (icon) return [{ id, label, url, icon }]
    }
    return []
  })
  installedApps = apps
  return apps
}

export function useWorkspaceOpenApps(enabled: boolean) {
  const [apps, setApps] = useState<WorkspaceOpenApp[]>([])
  const { id } = useSnapshot(preference.state)
  useEffect(() => {
    if (!enabled) return
    try {
      preference.load()
      setApps(detectWorkspaceOpenApps())
    } catch {
      setApps([])
    }
  }, [enabled])
  return enabled ? { apps, preferred: preferredWorkspaceApp(apps, id ?? null) } : { apps: [] }
}

export function openProjectInApp(path: string, app: WorkspaceOpenApp) {
  preference.choose(app.id)
  return openWorkspacePathInApp(path, app)
}

export async function openWorkspacePathInApp(path: string, app: WorkspaceOpenApp): Promise<void> {
  // Termy accepts its working directory via its new-tab URL, not a file URL.
  const url =
    app.id === 'termy' ? `termy://new?dir=${encodeURIComponent(path)}` : NSURL.fileURLWithPath(path)
  await NSWorkspace.shared.openWithApplicationAtConfiguration(
    [url],
    app.url,
    NSWorkspace_OpenConfiguration.init(),
  )
}

type FileApp = Omit<WorkspaceOpenApp, 'icon'>
function detectFileApp() {
  const workspace = NSWorkspace.shared
  const installed: FileApp[] = []
  for (const [id, label, bundles] of catalog) {
    for (const bundle of bundles) {
      const url = workspace.urlForApplicationWithBundleIdentifier(bundle)
      if (!url) continue
      installed.push({ id, label, url })
      break
    }
  }
  return preferredFileApp(installed, preference.load())
}

export function useFileApp(local: boolean) {
  const { id } = useSnapshot(preference.state)
  const [app, setApp] = useState<FileApp>()
  useEffect(() => {
    if (local) setApp(detectFileApp())
  }, [local, id])
  return local ? app : undefined
}

export async function openEditorFile(path: string, app: FileApp | undefined, line?: number) {
  const link = app && editorLineURL(app.id, path, line)
  if (link || !app) {
    if (!NSWorkspace.shared.open(link || NSURL.fileURLWithPath(path)))
      throw new Error('Could not open the file.')
    return
  }
  await NSWorkspace.shared.openWithApplicationAtConfiguration(
    [NSURL.fileURLWithPath(path)],
    app.url,
    NSWorkspace_OpenConfiguration.init(),
  )
}

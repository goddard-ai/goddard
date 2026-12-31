import type { NSMenu, NSMenuDelegate, NSMenuItem } from 'one/macos/AppKit'
import { desktopText, type DesktopLocale } from './desktop-language'
import type desktop from '../app/_desktop'

type MenuKey = Extract<Parameters<typeof desktopText>[1], `menu.${string}`>
const commands = {
  openSettings: 'menu.settings',
  newTask: 'menu.new_task',
  newTaskIn: 'menu.new_task_in',
  newProject: 'menu.new_project',
  runProjectScript: 'menu.run_project_script',
  palette: 'menu.command_palette',
  sidebar: 'menu.toggle_sidebar',
  rightPanel: 'menu.toggle_right_panel',
  gitPanel: 'menu.toggle_git_panel',
  focusComposer: 'menu.focus_composer',
  focusTerminal: 'menu.focus_terminal',
  modelPicker: 'menu.toggle_model_picker',
  branchPicker: 'menu.toggle_branch_picker',
  modePicker: 'menu.toggle_runtime_mode_picker',
  workspacePicker: 'menu.toggle_workspace',
  usagePanel: 'menu.toggle_usage_panel',
  fpsCounter: 'menu.toggle_fps_counter',
  closeSurface: 'menu.close_window',
  minimize: 'menu.minimize',
  zoom: 'menu.zoom',
  fullScreen: 'menu.toggle_full_screen',
} satisfies Record<keyof typeof desktop.commands, MenuKey>

const groups = ['menu.file', 'menu.edit', 'menu.view', 'menu.window'] as const
const edit = [
  'menu.undo',
  'menu.redo',
  'menu.cut',
  'menu.copy',
  'menu.paste',
  'menu.select_all',
] as const
const app = [
  'menu.about',
  'menu.settings',
  'menu.hide',
  'menu.hide_others',
  'menu.show_all',
  'menu.quit',
] as const

function label(locale: DesktopLocale, key: MenuKey) {
  return desktopText(locale, key, { app: 'Goddard' })
}

function identify(title: string, keys: readonly MenuKey[]) {
  return keys.find((key) =>
    (['en', 'ja', 'zh-CN'] as const).some((locale) => label(locale, key) === title),
  )
}

function translate(item: NSMenuItem, locale: DesktopLocale, defaults: readonly MenuKey[]) {
  const id = item.representedObject
  const key =
    typeof id === 'string' && Object.hasOwn(commands, id)
      ? commands[id as keyof typeof commands]
      : identify(item.title, defaults)
  if (key) item.title = label(locale, key)
}

// One's standard Settings item requires a separate settings window. Goddard
// opens Settings in the workspace, so move the registered command into its
// place once. One recreates the custom groups whenever the window becomes key.
function installSettings(application: NSMenu, source: NSMenu) {
  const command = source.items.find((item) => item.representedObject === 'openSettings')
  if (!command) return
  const items = application.items
  if (items.some((item) => item.representedObject === 'openSettings')) return
  const index = items.findIndex((item) => item.keyEquivalent === ',')
  if (index < 0) return
  source.removeItem(command)
  application.removeItemAt(index)
  application.insertItem(command, index)
}

export function applyDesktopMenus(main: NSMenu, locale: DesktopLocale, shortcuts?: NSMenuDelegate) {
  const items = main.items
  const application = items[0]?.submenu
  const source = items.find((item) => item.title === 'Workspace Commands')?.submenu
  if (!application || !source) return false
  installSettings(application, source)
  if (shortcuts) application.delegate = shortcuts
  for (const item of application.items) translate(item, locale, app)
  for (const item of items.slice(1)) {
    if (item.isHidden) continue
    const key = identify(item.title, groups)
    const menu = item.submenu
    if (!key || !menu) continue
    if (shortcuts && key !== 'menu.edit') menu.delegate = shortcuts
    item.title = menu.title = label(locale, key)
    for (const child of menu.items) translate(child, locale, key === 'menu.edit' ? edit : [])
  }
  return true
}

import { expect, test } from 'bun:test'
import desktop from '../app/_desktop'

test('File and View follow the GPUI catalog without stealing remapped or held shortcuts', async () => {
  const source = await Bun.file(new URL('../../../locales/app.yml', import.meta.url)).text()
  const labels = Bun.YAML.parse(source) as Record<string, { en: string }>
  const label = (name: string) => (name === '-' ? '-' : labels['menu.' + name]!.en)
  const commands = desktop.commands
  for (const [group, keys] of [
    ['file', ['new_task', 'new_task_in', 'new_project', 'run_project_script']],
    [
      'view',
      [
        'command_palette',
        '-',
        'toggle_sidebar',
        'toggle_right_panel',
        'toggle_git_panel',
        'focus_composer',
        'focus_terminal',
        'toggle_model_picker',
        'toggle_branch_picker',
        'toggle_runtime_mode_picker',
        'toggle_workspace',
        'toggle_usage_panel',
      ],
    ],
  ] as const) {
    const menu = desktop.menu.find((menu) => menu.label === label(group))!
    expect(
      menu.items.map((id) => {
        if (id === '-') return '-'
        const command = commands[id as keyof typeof commands]
        expect(command).not.toHaveProperty('shortcut')
        return 'label' in command ? command.label : undefined
      }),
    ).toEqual(keys.map(label))
  }
})

test('Window keeps native full screen and routes Command-W through the workspace', () => {
  const menu = desktop.menu.find((menu) => menu.label === 'Window')!
  expect(menu.items).toContain('fullScreen')
  expect(desktop.commands.fullScreen.role).toBe('toggleFullScreen')
  expect(menu.items.slice(-2)).toEqual(['fpsCounter', 'closeSurface'])
  expect(desktop.commands.fpsCounter).not.toHaveProperty('shortcut')
  expect(desktop.commands.closeSurface).not.toHaveProperty('shortcut')
  expect(desktop.commands.closeSurface).not.toHaveProperty('role')
})

test('native menu localization survives language changes and a One window reactivation', async () => {
  const { applyDesktopMenus } = await import('./desktop-menu-labels')
  type Menu = Parameters<typeof applyDesktopMenus>[0]
  function menu(
    title: string,
    items: Array<{ title: string; representedObject?: string; keyEquivalent?: string }>,
  ) {
    return {
      title,
      items,
      removeItem(item: (typeof items)[number]) {
        items.splice(items.indexOf(item), 1)
      },
      removeItemAt(index: number) {
        items.splice(index, 1)
      },
      insertItem(item: (typeof items)[number], index: number) {
        items.splice(index, 0, item)
      },
    }
  }
  const application = menu('Goddard', [
    { title: 'About Goddard' },
    { title: 'Settings…', keyEquivalent: ',' },
    { title: 'Services' },
    { title: 'Quit Goddard', keyEquivalent: 'q' },
  ])
  const edit = menu('Edit', [{ title: 'Undo', keyEquivalent: 'z' }, { title: 'Paste' }])
  const system = menu('Window', [{ title: 'Zoom' }])
  const defaults = [
    { title: 'Goddard', submenu: application },
    { title: 'Edit', submenu: edit },
    { title: 'Window', submenu: system, isHidden: true },
  ]
  function refresh() {
    return {
      items: [
        ...defaults,
        ...desktop.menu.map((group) => ({
          title: group.label,
          isHidden: desktop.windows.main.hideMenu.some((name) => name === group.label),
          submenu: menu(
            group.label,
            group.items.map((id) => ({ title: id, representedObject: id })),
          ),
        })),
      ],
    }
  }
  expect(applyDesktopMenus({ items: defaults } as unknown as Menu, 'ja')).toBeFalse()
  const first = refresh()
  expect(applyDesktopMenus(first as unknown as Menu, 'ja')).toBeTrue()
  const settings = application.items[1]!
  expect(settings).toMatchObject({ title: '設定…', representedObject: 'openSettings' })
  expect(application.items.map((item) => item.title)).toEqual([
    'Goddard について',
    '設定…',
    'Services',
    'Goddard を終了',
  ])
  expect(edit.items[0]).toEqual({ title: '取り消す', keyEquivalent: 'z' })
  expect(system.title).toBe('Window')
  expect(first.items.find((row) => row.title === 'ファイル')?.submenu.items[0]?.title).toBe(
    '新規タスク',
  )
  applyDesktopMenus(first as unknown as Menu, 'zh-CN')
  expect(edit.title).toBe('编辑')
  expect(settings.title).toBe('设置…')
  expect(first.items.find((row) => row.title === '文件')?.submenu.items[0]?.title).toBe('新建任务')
  const second = refresh()
  applyDesktopMenus(second as unknown as Menu, 'ja')
  expect(application.items[1]).toBe(settings)
  expect(application.items.length).toBe(4)
  expect(second.items.find((row) => row.title === '表示')?.submenu.items[0]?.title).toBe(
    'コマンドパレット…',
  )
  applyDesktopMenus(second as unknown as Menu, 'en')
  expect(settings.title).toBe('Settings…')
  expect(edit.title).toBe('Edit')
  expect(
    application.items.filter((item) => item.representedObject === 'openSettings'),
  ).toHaveLength(1)
})

test('menu tracking shows profile hints and releases keys back to the workspace', async () => {
  const { desktopMenuShortcuts } = await import('./desktop-menu-shortcuts')
  const bytes = new TextEncoder().encode(
    JSON.stringify({
      overrides: [
        { command_id: 'app.toggle_sidebar', operation: 'unbind' },
        { command_id: 'app.toggle_git_panel', operation: 'replace', sequence: [['ctrl', 'h']] },
        {
          command_id: 'workspace.toggle_model_picker',
          operation: 'replace',
          sequence: [['cmd', 'k'], ['m']],
        },
      ],
    }),
  )
  const delegate = desktopMenuShortcuts(bytes.buffer)
  const items = [
    'newTask',
    'sidebar',
    'gitPanel',
    'modelPicker',
    'fpsCounter',
    'openSettings',
    'closeSurface',
  ].map((id) => ({
    title: id,
    representedObject: id,
    keyEquivalent: '',
  }))
  const menu = { items } as unknown as Parameters<NonNullable<typeof delegate.menuWillOpen>>[0]
  for (let i = 0; i < 2; i++) {
    delegate.menuWillOpen!(menu)
    expect(items.map((item) => item.keyEquivalent)).toEqual(['n', '', 'h', '', 'f', ',', 'w'])
    expect(items[2]).toMatchObject({ keyEquivalentModifierMask: ['control'] })
    expect(items[3]?.title).toBe('modelPicker    ⌘K M')
    expect(items[4]).toMatchObject({ keyEquivalentModifierMask: ['option', 'shift', 'command'] })
    delegate.menuDidClose!(menu)
    expect(items.map((item) => item.keyEquivalent)).toEqual(['', '', '', '', '', '', ''])
    expect(items[3]?.title).toBe('modelPicker')
  }
})

test('Close Window follows the same remapped chord in the menu and workspace', async () => {
  const { desktopMenuShortcuts } = await import('./desktop-menu-shortcuts')
  const { terminalShortcuts, terminalShortcutMatcher } = await import('./terminal-shortcuts')
  const bytes = new TextEncoder().encode(
    JSON.stringify({
      overrides: [
        { command_id: 'app.close_window', operation: 'replace', sequence: [['cmd', 'y'], ['w']] },
      ],
    }),
  ).buffer as ArrayBuffer
  const delegate = desktopMenuShortcuts(bytes)
  const item = { title: 'Close Window', representedObject: 'closeSurface', keyEquivalent: '' }
  const menu = { items: [item] } as unknown as Parameters<
    NonNullable<typeof delegate.menuWillOpen>
  >[0]
  delegate.menuWillOpen!(menu)
  expect(item.title).toBe('Close Window    ⌘Y W')
  delegate.menuDidClose!(menu)
  expect(item.title).toBe('Close Window')
  const matcher = terminalShortcutMatcher(terminalShortcuts(bytes))
  const key = {
    key: 'w',
    code: 'KeyW',
    metaKey: true,
    ctrlKey: false,
    altKey: false,
    shiftKey: false,
    defaultPrevented: false,
    isComposing: false,
    repeat: false,
  }
  expect(matcher.match(key, false)).toBeNull()
  expect(matcher.match({ ...key, key: 'y' }, false)).toBe('prefix')
  matcher.reset()
  expect(matcher.match({ ...key, metaKey: false }, false)).toBeNull()
  expect(matcher.match({ ...key, key: 'y' }, false)).toBe('prefix')
  expect(matcher.match({ ...key, metaKey: false }, false)).toBe('close')
})

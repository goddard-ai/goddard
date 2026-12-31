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
  expect(menu.items).toContain('closeSurface')
  expect(desktop.commands.closeSurface.shortcut).toBe('Mod+W')
  expect(desktop.commands.closeSurface).not.toHaveProperty('role')
})

import { useCommand } from 'one'
import type desktop from '../app/_desktop'

type MenuCommand = keyof typeof desktop.commands

// Native menus can be invoked while a picker owns input. Only let the
// picker itself dismiss its surface, without accepting the selected row.
export function useDesktopMenuCommand(
  id: MenuCommand,
  enabled: boolean,
  run: () => unknown,
  open = false,
) {
  useCommand(
    id,
    () => {
      if (
        !open &&
        document.querySelector(
          '[role="dialog"], [role="alertdialog"], [role="menu"], [role="listbox"]',
        )
      )
        return
      return run()
    },
    { enabled },
  )
}

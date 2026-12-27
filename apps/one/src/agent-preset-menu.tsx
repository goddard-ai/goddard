import { Menu } from 'one/ui'
import { AccessIcon } from './workspace-keyboard-picker'
import { PickerIcon } from './picker-icon'
import type { agentPresetMenu } from './agent-presets'
import styles from './access-picker.style'
import chip from './composer-workspace.style'

export function AgentPresetMenu({
  menu,
  disabled,
  refresh,
  choose,
}: {
  menu: NonNullable<ReturnType<typeof agentPresetMenu>>
  disabled: boolean
  refresh: () => void
  choose: (id: string) => void
}) {
  return (
    <Menu.Root
      onOpenChange={(open) => {
        if (open) refresh()
      }}
    >
      <Menu.Trigger className={chip.chip} disabled={disabled} aria-label={menu.label}>
        <span className={styles.icon}>
          <AccessIcon icon="bot" size={12} />
        </span>
        <span className={styles.chipLabel}>{menu.label}</span>
      </Menu.Trigger>
      <Menu.Popup side="top" align="start" className={styles.menu} data-preset="true">
        {menu.rows.map((row) => (
          <Menu.Item
            key={row.id}
            label={row.label}
            role="menuitemradio"
            aria-checked={row.selected}
            className={styles.option}
            data-preset="true"
            disabled={disabled}
            onClick={() => choose(row.id)}
          >
            <span className={styles.content}>
              <span className={styles.name} data-selected={row.selected}>
                {row.label}
              </span>
              <span className={styles.description}>{row.description}</span>
            </span>
            {row.selected && <PickerIcon icon="check" size={11} />}
          </Menu.Item>
        ))}
      </Menu.Popup>
    </Menu.Root>
  )
}

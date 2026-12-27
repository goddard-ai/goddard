import { Fragment, useContext, useEffect, useState } from 'react'
import { Menu, Tooltip } from 'one/ui'
import { desktopText, DesktopLanguage } from './desktop-language'
import { desktopShortcutProfile } from './desktop-shortcuts.macos'
import type { ModelTraits } from './model-traits'
import type { ModelTrait } from './model-settings'
import { effortKeys } from './workspace-keyboard'
import { PickerIcon } from './picker-icon'
import { zapMark } from './provider-marks'
import chip from './composer-workspace.style'
import styles from './access-picker.style'
import hint from './goal-chip.style'

export function ModelTraitsMenu({
  traits,
  disabled,
  choose,
}: {
  traits: ModelTraits
  disabled: boolean
  choose: (field: ModelTrait, value: string | null) => void
}) {
  const locale = useContext(DesktopLanguage)
  const title = desktopText(locale, 'models.options')
  const [shortcut, setShortcut] = useState<string>()
  useEffect(() => {
    setShortcut(traits.hasEffort ? effortKeys(desktopShortcutProfile()).hint : undefined)
  }, [traits.hasEffort])
  const label = [title, traits.label, traits.fast && desktopText(locale, 'keyboard_options.fast')]
    .filter(Boolean)
    .join(', ')
  return (
    <Menu.Root>
      <Tooltip.Root>
        <Tooltip.Trigger
          render={
            <Menu.Trigger
              className={chip.chip}
              data-traits="true"
              data-accent={traits.fast}
              aria-label={label}
              disabled={disabled}
            />
          }
        >
          {traits.fast && (
            <svg
              aria-hidden="true"
              width={12}
              height={12}
              viewBox={zapMark.viewBox}
              fill="currentColor"
            >
              {zapMark.paths.map((path, index) => (
                <path key={index} {...path} />
              ))}
            </svg>
          )}
          <span className={styles.chipLabel}>{traits.label}</span>
        </Tooltip.Trigger>
        <Tooltip.Popup side="top" sideOffset={6} className={hint.tooltip}>
          {title}
          {shortcut && <span className={styles.shortcut}>{shortcut}</span>}
        </Tooltip.Popup>
      </Tooltip.Root>
      <Menu.Popup side="top" align="start" className={styles.menu} data-traits="true">
        {traits.sections.map((section, index) => (
          <Fragment key={section.field}>
            {index > 0 && <Menu.Separator className={styles.separator} />}
            <Menu.Group>
              <Menu.GroupLabel className={styles.section}>{section.title}</Menu.GroupLabel>
              {section.choices.map((row) => (
                <Menu.Item
                  key={JSON.stringify(row.value)}
                  className={styles.option}
                  data-traits="true"
                  role="menuitemradio"
                  aria-checked={row.selected}
                  disabled={disabled}
                  label={row.label}
                  onClick={() => choose(section.field, row.value)}
                >
                  <span className={styles.content}>
                    <span className={styles.chipLabel}>{row.label}</span>
                  </span>
                  {row.selected && <PickerIcon icon="check" size={11} />}
                </Menu.Item>
              ))}
            </Menu.Group>
          </Fragment>
        ))}
      </Menu.Popup>
    </Menu.Root>
  )
}

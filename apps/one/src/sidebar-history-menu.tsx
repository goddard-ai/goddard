import { Menu } from 'one/ui'
import { useContext } from 'react'
import { desktopText, DesktopLanguage } from './desktop-language'
import { FollowUpIcon } from './follow-up-icon'
import { PickerIcon } from './picker-icon'
import type { SidebarHistory } from './sidebar-history'
import styles from './sidebar-history-menu.style'

export function SidebarHistoryMenu({
  history,
  change,
  add,
}: {
  history: SidebarHistory
  change: (value: Partial<SidebarHistory>) => void
  add: () => void
}) {
  const locale = useContext(DesktopLanguage)
  const label = desktopText(locale, 'sidebar.options')
  const option = (
    name: string,
    values: [string, string],
    index: number,
    select: (index: number) => void,
  ) => (
    <Menu.SubmenuRoot>
      <Menu.SubmenuTrigger className={styles.item}>
        <span>{name}</span>
        <span className={styles.value}>{values[index]}</span>
        <PickerIcon icon="next" />
      </Menu.SubmenuTrigger>
      <Menu.Popup className={styles.popup}>
        {values.map((value, i) => (
          <Menu.Item
            key={value}
            className={styles.item}
            label={value}
            aria-checked={i === index}
            role="menuitemradio"
            onClick={() => select(i)}
          >
            <span className={styles.check}>{i === index && <PickerIcon icon="check" />}</span>
            {value}
          </Menu.Item>
        ))}
      </Menu.Popup>
    </Menu.SubmenuRoot>
  )
  return (
    <Menu.Root>
      <Menu.Trigger className={styles.trigger} aria-label={label}>
        <FollowUpIcon name="ellipsis" size={14} />
      </Menu.Trigger>
      <Menu.Popup className={styles.popup} side="bottom" align="start">
        <Menu.Item className={styles.item} onClick={add}>
          {desktopText(locale, 'project.new_project')}
        </Menu.Item>
        <Menu.Separator className={styles.separator} />
        {option(
          desktopText(locale, 'sidebar.grouping'),
          [
            desktopText(locale, 'sidebar.grouping_project'),
            desktopText(locale, 'sidebar.grouping_date'),
          ],
          history.grouping === 'project' ? 0 : 1,
          (i) => change({ grouping: i === 0 ? 'project' : 'date' }),
        )}
        {history.grouping === 'project' &&
          option(
            desktopText(locale, 'sidebar.project_order'),
            [
              desktopText(locale, 'sidebar.project_order_recent'),
              desktopText(locale, 'sidebar.project_order_manual'),
            ],
            history.projectOrdering === 'recent' ? 0 : 1,
            (i) => change({ projectOrdering: i === 0 ? 'recent' : 'manual' }),
          )}
        {option(
          desktopText(locale, 'sidebar.ordering'),
          [
            desktopText(locale, 'sidebar.ordering_last_updated'),
            desktopText(locale, 'sidebar.ordering_last_created'),
          ],
          history.ordering === 'last_updated' ? 0 : 1,
          (i) => change({ ordering: i === 0 ? 'last_updated' : 'last_created' }),
        )}
      </Menu.Popup>
    </Menu.Root>
  )
}

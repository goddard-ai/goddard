import { Tooltip } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import { useContext } from 'react'
import { DesktopLanguage, desktopText } from './desktop-language'
import styles from './missing-project-folder.style'
import toolbar from './workspace-review-toolbar.style'

const Locate = createButton(() => styles.missingFolder)

export function MissingProjectFolder({ name, locate }: { name: string; locate: () => void }) {
  const locale = useContext(DesktopLanguage)
  return (
    <Tooltip.Root>
      <Tooltip.Trigger
        render={
          <Locate
            type="button"
            aria-label={desktopText(locale, 'project.locate_prompt', { name })}
            onClick={locate}
          />
        }
      >
        <svg
          width="11"
          height="11"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="2"
          strokeLinecap="round"
          strokeLinejoin="round"
          aria-hidden="true"
        >
          <path d="m21.73 18-8-14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.73-3ZM12 9v4m0 4h.01" />
        </svg>
      </Tooltip.Trigger>
      <Tooltip.Popup className={toolbar.tip}>
        {desktopText(locale, 'project.folder_missing')}
      </Tooltip.Popup>
    </Tooltip.Root>
  )
}

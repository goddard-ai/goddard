import { createButton } from 'onyxia/pandacss'
import { PickerIcon } from './picker-icon'
import { useContext, type ComponentProps, type ReactNode } from 'react'
import { ComposerProject } from './composer-project'
import { DesktopLanguage, desktopText } from './desktop-language'
import { GoddardMark } from './provider-mark'
import styles from './new-task-greeting.style'

type Props = Omit<
  ComponentProps<typeof ComposerProject>,
  'draft' | 'greeting' | 'label' | 'client'
> & {
  client: ComponentProps<typeof ComposerProject>['client'] | null
  label?: string
  saved?: boolean
  projectless: boolean
  children?: ReactNode
}

export function NewTaskGreeting({ saved, projectless, label, client, children, ...picker }: Props) {
  const locale = useContext(DesktopLanguage)
  const name = label || desktopText(locale, 'project.your_project')
  return (
    <div className={styles.root}>
      <GoddardMark className={styles.logo} />
      <div className={styles.title}>
        {projectless ? (
          desktopText(locale, 'onboarding.what_should_we_build')
        ) : (
          <>
            <span>{desktopText(locale, 'onboarding.what_should_we_build_in')}</span>
            {client ? (
              <ComposerProject {...picker} client={client} label={name} draft={!saved} greeting />
            ) : (
              <span>{name}</span>
            )}
            <span>{desktopText(locale, 'onboarding.question_mark')}</span>
          </>
        )}
      </div>
      <div className={styles.slot}>{children}</div>
    </div>
  )
}

const OpenFolder = createButton(() => styles.open)
const WithoutProject = createButton(() => styles.without)

export function OpenProjectGreeting({
  external,
  disabled,
  open,
  withoutProject,
}: {
  external: boolean
  disabled: boolean
  open: () => void
  withoutProject: () => void
}) {
  const locale = useContext(DesktopLanguage)
  return (
    <div className={styles.onboarding}>
      <GoddardMark className={styles.logo} />
      <div className={styles.headline}>
        {desktopText(locale, 'onboarding.open_project_to_begin')}
      </div>
      <div className={styles.description}>
        {desktopText(locale, external ? 'onboarding.web_description' : 'onboarding.description')}
      </div>
      <OpenFolder type="button" disabled={disabled} onClick={open}>
        {desktopText(locale, 'onboarding.open_project_folder')}
      </OpenFolder>
      <WithoutProject type="button" disabled={disabled} onClick={withoutProject}>
        <span className={styles.icon}>
          <PickerIcon icon="close" size={11} />
        </span>
        {desktopText(locale, 'project.no_project')}
      </WithoutProject>
    </div>
  )
}

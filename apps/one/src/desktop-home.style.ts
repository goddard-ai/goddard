import { css } from '../styled-system/css/index.mjs'

export default {
  taskRow: css({ display: 'flex', alignItems: 'center', gap: '6px' }),
  taskTitle: css({
    flex: '1',
    minWidth: '0',
    overflow: 'hidden',
    textOverflow: 'ellipsis',
    whiteSpace: 'nowrap',
  }),
  projectHeading: css({ display: 'flex', alignItems: 'center', justifyContent: 'space-between' }),
  newTaskButton: css({
    display: 'flex',
    alignItems: 'center',
    justifyContent: 'center',
    width: '24px',
    height: '24px',
    border: '0',
    borderRadius: '5px',
    background: 'transparent',
    color: 'var(--text-secondary)',
    cursor: 'default',
    _hover: { background: 'var(--selected)' },
    _focusVisible: { outline: '2px solid var(--accent)' },
  }),
  newTaskOptions: css({
    display: 'flex',
    alignItems: 'center',
    gap: '12px',
    maxWidth: '800px',
    width: '100%',
    marginInline: 'auto',
    padding: '0 20px 8px',
    color: 'var(--text-secondary)',
  }),
}

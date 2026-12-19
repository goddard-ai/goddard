import { css } from '../styled-system/css/index.mjs'

export default {
  row: css({
    width: '100%',
    height: '26px',
    paddingX: '10px',
    display: 'flex',
    alignItems: 'center',
    gap: '6px',
    border: 0,
    background: 'transparent',
    color: 'var(--text-secondary)',
    textAlign: 'left',
    fontSize: '12.5px',
    cursor: 'default',
    _hover: { background: 'var(--selected)' },
    _focusVisible: { outline: '2px solid var(--accent)' },
    '&[aria-current=true]': { background: 'var(--selected)' },
  }),
  graph: css({ flexShrink: 0 }),
  line: css({ fill: 'none', stroke: 'var(--hairline)', strokeWidth: '1px' }),
  baseDot: css({ fill: 'var(--text-ghost)' }),
  worktreeDot: css({ fill: 'var(--accent)' }),
  subject: css({
    minWidth: 0,
    flex: 1,
    overflow: 'hidden',
    textOverflow: 'ellipsis',
    whiteSpace: 'nowrap',
  }),
  unpushed: css({ flexShrink: 0, color: 'var(--accent)' }),
  age: css({ flexShrink: 0, color: 'var(--text-tertiary)', fontSize: '11px' }),
}

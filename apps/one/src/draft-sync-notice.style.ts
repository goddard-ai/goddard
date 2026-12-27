import { css } from '../styled-system/css/index.mjs'

export default {
  slot: css({
    display: 'flex',
    height: '38px',
    maxWidth: '100%',
    marginTop: '-8px',
    justifyContent: 'center',
  }),
  strip: css({
    display: 'flex',
    alignItems: 'center',
    height: '26px',
    marginTop: '12px',
    padding: '0 10px',
    gap: '6px',
    maxWidth: '100%',
    color: 'var(--text-tertiary)',
  }),
  summary: css({
    minWidth: 0,
    flex: 1,
    whiteSpace: 'nowrap',
    overflow: 'hidden',
    textOverflow: 'ellipsis',
  }),
  action: css({
    display: 'flex',
    alignItems: 'center',
    flexShrink: 0,
    height: '20px',
    padding: '0 8px',
    gap: '5px',
    border: 0,
    borderRadius: '5px',
    color: 'var(--text-secondary)',
    background: 'rgba(var(--neutral-rgb), 0.03)',
    _hover: { background: 'var(--selected)' },
    _active: { opacity: 0.8 },
    _focusVisible: { outline: '2px solid var(--accent)' },
  }),
}

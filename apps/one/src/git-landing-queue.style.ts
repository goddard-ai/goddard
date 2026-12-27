import { css } from '../styled-system/css/index.mjs'

export default {
  section: css({
    display: 'flex',
    flexDirection: 'column',
    padding: '8px',
    gap: '6px',
    fontSize: 'calc(12px * var(--ui-font-scale, 1))',
  }),
  header: css({
    display: 'flex',
    alignItems: 'center',
    gap: '3px',
    border: 0,
    padding: 0,
    fontSize: 'inherit',
    color: 'var(--text)',
    background: 'transparent',
    borderRadius: '6px',
    _focusVisible: { outline: '2px solid var(--accent)' },
  }),
  row: css({ display: 'flex', alignItems: 'center', gap: '8px' }),
  label: css({ flex: 1, minWidth: 0, overflowWrap: 'anywhere' }),
  action: css({
    padding: '5px 6px',
    borderRadius: '6px',
    border: 0,
    background: 'transparent',
    color: 'var(--accent)',
    fontSize: 'inherit',
    _focusVisible: { outline: '2px solid var(--accent)' },
  }),
}

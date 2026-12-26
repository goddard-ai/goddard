import { css } from '../styled-system/css/index.mjs'

export default {
  card: css({
    marginTop: '8px', minWidth: 0, borderRadius: '15px', overflow: 'hidden',
    border: '1px solid var(--hairline)', background: 'var(--overlay, var(--raised))',
    fontSize: 'calc(12.5px * var(--ui-font-scale, 1))',
  }),
  header: css({ display: 'flex', alignItems: 'center', minHeight: '58px', gap: '10px', padding: '9px 12px' }),
  icon: css({
    display: 'grid', placeItems: 'center', flexShrink: 0, width: '36px', height: '36px',
    borderRadius: '11px', background: 'var(--selected)', color: 'var(--text-tertiary)',
  }),
  summary: css({ flex: 1, minWidth: 0, display: 'flex', flexDirection: 'column', gap: '2px' }),
  counts: css({ display: 'flex', gap: '6px' }),
  added: css({ color: 'var(--success, #5e9a68)' }),
  removed: css({ color: 'var(--error, #d34d4d)' }),
  review: css({
    minHeight: '28px', paddingInline: '10px', borderRadius: '9px',
    border: '1px solid var(--hairline)', color: 'var(--text-secondary)', background: 'transparent',
    _hover: { background: 'var(--selected)' }, _focusVisible: { outline: '2px solid var(--accent)' },
  }),
  row: css({
    display: 'flex', alignItems: 'center', gap: '6px', width: '100%', height: '34px',
    paddingInline: '12px', border: '0', borderTop: '1px solid var(--hairline)',
    background: 'transparent', color: 'var(--text-secondary)',
    _hover: { background: 'var(--selected)' }, _focusVisible: { outline: '2px solid var(--accent)', outlineOffset: '-2px' },
  }),
  path: css({ flex: 1, minWidth: 0, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap', textAlign: 'left' }),
  hint: css({ color: 'var(--text-tertiary)' }),
  spinner: css({
    animation: 'spin 1.5s linear infinite',
    '@media (prefers-reduced-motion: reduce)': { animation: 'none' },
  }),
}

import { css } from '../styled-system/css/index.mjs'
export default {
  card: css({
    padding: '15px 20px',
    borderRadius: '16px',
    background: 'var(--raised)',
    '& > div > svg': { width: '20px', color: 'var(--text-tertiary)' },
  }),
  header: css({ display: 'flex', alignItems: 'center', gap: '12px', marginBottom: '13px' }),
  row: css({
    display: 'flex',
    alignItems: 'center',
    gap: '10px',
    paddingBlock: '8px',
    fontSize: '12.5px',
    '&:nth-child(3)': { borderTop: '1px solid var(--hairline)' },
  }),
  label: css({ width: '80px', flexShrink: 0, color: 'var(--text-tertiary)' }),
  value: css({ flex: 1, minWidth: 0, truncate: true, fontFamily: 'monospace' }),
  copy: css({
    display: 'flex',
    alignItems: 'center',
    height: '27px',
    paddingInline: '9px',
    gap: '5px',
    borderRadius: '8px',
    fontSize: '12.5px',
    color: 'var(--text-secondary)',
    border: '1px solid var(--hairline)',
    _hover: { background: 'var(--selected)' },
    _focusVisible: { outline: '2px solid var(--accent)' },
  }),
}

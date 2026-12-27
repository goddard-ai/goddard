import { css } from '../styled-system/css/index.mjs'

const row = { display: 'flex', alignItems: 'center', gap: '10px' } as const

export default {
  card: css({
    background: 'var(--raised)',
    borderRadius: '16px',
    padding: '14px 20px',
    fontSize: '12.5px',
  }),
  header: css({ ...row, gap: '12px', '& svg': { color: 'var(--text-tertiary)' } }),
  permission: css({
    ...row,
    marginTop: '10px',
    paddingTop: '10px',
    borderTop: '1px solid var(--hairline)',
  }),
  action: css({
    height: '25px',
    paddingInline: '9px',
    borderRadius: '8px',
    fontSize: '12.5px',
    border: '1px solid var(--border-strong, var(--hairline))',
    color: 'var(--text-secondary)',
    _hover: { background: 'var(--selected)', color: 'var(--text)' },
    _focusVisible: { outline: '2px solid var(--accent)' },
    _disabled: { opacity: 0.6 },
  }),
  granted: css({ ...row, gap: '5px', paddingInline: '4px', height: '25px', color: 'var(--diff-add)' }),
  check: css({
    marginTop: '11px',
    '& button': { height: '28px', paddingInline: '11px', borderRadius: '9px' },
  }),
  app: css({
    ...row,
    paddingBlock: '9px',
    '&:not(:last-child)': { borderBottom: '1px solid var(--hairline)' },
  }),
  name: css({ fontSize: '12.5px', fontWeight: 500 }),
  identifier: css({ marginTop: '2px', color: 'var(--text-tertiary)', truncate: true }),
  icon: css({ width: '32px', height: '32px', flexShrink: 0, borderRadius: '9px' }),
  empty: css({ paddingBlock: '12px', color: 'var(--text-tertiary)' }),
}

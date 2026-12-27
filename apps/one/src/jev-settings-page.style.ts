import { css } from '../styled-system/css/index.mjs'
const control = {
  border: '1px solid var(--hairline)',
  color: 'var(--text)',
  fontSize: '12.5px',
  background: 'transparent',
  borderRadius: '8px',
  padding: '6px 10px',
  _focusVisible: { outline: '2px solid var(--accent)' },
  _hover: { background: 'var(--selected)' },
}
export default {
  card: css({
    background: 'var(--raised)',
    borderRadius: '16px',
    overflow: 'hidden',
    display: 'flex',
    flexDirection: 'column',
  }),
  row: css({
    display: 'flex',
    alignItems: 'center',
    gap: '12px',
    minHeight: '66px',
    padding: '13px 20px',
    '& + &': { borderTop: '1px solid var(--hairline)' },
  }),
  header: css({
    display: 'flex',
    alignItems: 'center',
    gap: '8px',
    padding: '13px 20px',
    fontWeight: 500,
    fontSize: '13.5px',
  }),
  footer: css({
    display: 'flex',
    alignItems: 'center',
    justifyContent: 'flex-end',
    gap: '8px',
    padding: '0 20px 13px',
    fontSize: '12px',
  }),
  button: css(control),
  select: css({ ...control, width: '200px', flexShrink: 0, textAlign: 'left', truncate: true }),
  ready: css({ fontSize: '12px', color: 'var(--success, var(--text))' }),
  warning: css({ fontSize: '12px', color: 'var(--warning)' }),
}

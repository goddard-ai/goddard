import { css } from '../styled-system/css/index.mjs'
const row = { display: 'flex', alignItems: 'center', gap: '8px', minWidth: 0 } as const
export default {
  panel: css({ display: 'flex', flexDirection: 'column', padding: '0 4px 4px 16px' }),
  heading: css({
    marginTop: '12px',
    fontSize: 'calc(11.5px * var(--ui-font-scale, 1))',
    fontWeight: 500,
    color: 'var(--text-tertiary)',
  }),
  row: css({ ...row, marginTop: '6px', fontSize: 'calc(12.5px * var(--ui-font-scale, 1))' }),
  sessions: css({
    ...row,
    marginTop: '2px',
    marginLeft: '12px',
    fontSize: 'calc(11.5px * var(--ui-font-scale, 1))',
    color: 'var(--text-secondary)',
  }),
  link: css({
    ...row,
    marginTop: '14px',
    fontWeight: 500,
    fontSize: 'calc(12.5px * var(--ui-font-scale, 1))',
  }),
  label: css({ flex: 1, minWidth: 0, overflowWrap: 'anywhere' }),
  hint: css({ fontSize: 'calc(11px * var(--ui-font-scale, 1))', color: 'var(--text-tertiary)' }),
  warning: css({ fontSize: 'calc(11px * var(--ui-font-scale, 1))', color: 'var(--warning)' }),
  end: css({ display: 'flex', justifyContent: 'flex-end', marginTop: '10px' }),
}

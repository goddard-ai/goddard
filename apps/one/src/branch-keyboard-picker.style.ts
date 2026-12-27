import { css } from '../styled-system/css/index.mjs'

export default {
  search: css({ height: '48px', display: 'flex', alignItems: 'center', padding: '0 10px 6px' }),
  field: css({
    display: 'flex',
    alignItems: 'center',
    width: '100%',
    height: '34px',
    paddingInline: '10px',
    gap: '8px',
    borderRadius: '11px',
    background: 'var(--composer)',
    color: 'var(--text-secondary)',
  }),
  create: css({
    padding: '14px',
    display: 'flex',
    flexDirection: 'column',
    gap: '9px',
    fontSize: 'calc(12.5px * var(--ui-font-scale, 1))',
    color: 'var(--text-tertiary)',
  }),
  name: css({
    display: 'flex',
    alignItems: 'center',
    height: '38px',
    paddingInline: '10px',
    borderRadius: '11px',
    border: '1px solid var(--hairline)',
    background: 'var(--composer)',
  }),
  list: css({
    display: 'flex',
    flexDirection: 'column',
    maxHeight: 'clamp(120px, calc(100vh - 190px), 440px)',
    minHeight: 0,
  }),
  empty: css({
    height: '64px',
    display: 'flex',
    alignItems: 'center',
    justifyContent: 'center',
    color: 'var(--text-tertiary)',
    fontSize: 'calc(12.5px * var(--ui-font-scale, 1))',
  }),
  row: css({ width: '100%', _disabled: { opacity: 0.5 } }),
}

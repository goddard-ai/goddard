import { css } from '../styled-system/css/index.mjs'

export default {
  page: css({
    width: '540px',
    maxWidth: 'calc(100% - 32px)',
    maxHeight: 'calc(100% - 32px)',
    overflowY: 'auto',
    display: 'flex',
    flexDirection: 'column',
    gap: '12px',
    padding: '20px',
    borderRadius: '16px',
    background: 'var(--raised)',
    color: 'var(--text)',
    border: '1px solid var(--line)',
  }),
  fields: css({ display: 'flex', flexDirection: 'column', gap: '12px' }),
  field: css({ display: 'flex', flexDirection: 'column', gap: '4px' }),
  script: css({ minHeight: '100px', fontFamily: 'monospace' }),
  row: css({ display: 'flex', alignItems: 'center', gap: '8px' }),
  label: css({ flex: 1, minWidth: 0, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }),
}

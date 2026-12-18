import { css } from '../styled-system/css/index.mjs'

export default {
  panel: css({
    width: '320px',
    flexShrink: 0,
    borderLeft: '1px solid var(--hairline)',
    background: 'var(--raised)',
    color: 'var(--text)',
    overflowY: 'auto',
    padding: '12px',
    fontSize: '12px',
  }),
  header: css({
    display: 'flex',
    alignItems: 'center',
    justifyContent: 'space-between',
    marginBottom: '12px',
  }),
  row: css({
    display: 'flex',
    width: '100%',
    padding: '6px',
    textAlign: 'left',
    gap: '8px',
    background: 'transparent',
    border: '0',
    color: 'inherit',
    cursor: 'pointer',
  }),
  file: css({ display: 'flex', alignItems: 'center' }),
  patch: css({
    whiteSpace: 'pre-wrap',
    overflowWrap: 'anywhere',
    fontFamily: 'monospace',
    fontSize: '11px',
  }),
}

import { css } from '../styled-system/css/index.mjs'

export default {
  editor: css({ display: 'flex', flexDirection: 'column', gap: '8px', width: '100%' }),
  input: css({
    width: '100%',
    minHeight: '80px',
    padding: '10px',
    border: '1px solid var(--hairline)',
    borderRadius: '10px',
    background: 'var(--raised)',
    color: 'var(--text)',
  }),
  actions: css({ display: 'flex', gap: '8px', justifyContent: 'flex-end' }),
}

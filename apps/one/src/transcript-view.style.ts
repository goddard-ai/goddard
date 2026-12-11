import { cva } from '../styled-system/css/index.mjs'

export default {
  copyButton: cva({
    base: {
      display: 'flex',
      alignItems: 'center',
      justifyContent: 'center',
      width: '27px',
      height: '27px',
      padding: '0',
      border: '0',
      borderRadius: '10px',
      background: 'transparent',
      color: 'var(--text-ghost)',
      cursor: 'default',
      _hover: { background: 'var(--selected)' },
      _focusVisible: { outline: '2px solid var(--accent)' },
    },
  }),
}

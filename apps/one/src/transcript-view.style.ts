import { css, cva } from '../styled-system/css/index.mjs'

export default {
  attachments: css({ display: 'flex', flexWrap: 'wrap', gap: '6px', marginTop: '6px' }),
  attachment: css({
    display: 'flex',
    alignItems: 'center',
    gap: '5px',
    padding: '4px 7px',
    border: '1px solid var(--hairline)',
    borderRadius: '8px',
    color: 'var(--text-secondary)',
  }),
  imageAttachment: css({ padding: '0', overflow: 'hidden', borderRadius: '11px' }),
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

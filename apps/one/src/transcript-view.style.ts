import { css, cva } from '../styled-system/css/index.mjs'

export default {
  fileChangeRow: css({ display: 'flex', alignItems: 'center', minWidth: 0, gap: '6px' }),
  match: css({
    backgroundColor: 'rgba(249, 206, 31, 0.20)',
    '@media (prefers-color-scheme: dark)': { backgroundColor: 'rgba(239, 192, 6, 0.18)' },
  }),
  activeMatch: css({
    backgroundColor: 'rgba(255, 138, 20, 0.70)',
    '@media (prefers-color-scheme: dark)': { backgroundColor: 'rgba(255, 128, 0, 0.78)' },
  }),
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
  tooltip: css({
    padding: '6px 9px',
    borderRadius: '8px',
    border: '1px solid var(--hairline)',
    background: 'var(--raised)',
    color: 'var(--text)',
    fontSize: '12px',
    lineHeight: '16px',
  }),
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

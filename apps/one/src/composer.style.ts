import { cva, css } from '../styled-system/css/index.mjs'

export default {
  attachments: css({ display: 'flex', flexWrap: 'wrap', gap: '6px', marginBottom: '8px' }),
  attachment: css({
    display: 'flex',
    alignItems: 'center',
    gap: '5px',
    padding: '4px 6px',
    border: '1px solid var(--hairline)',
    borderRadius: '8px',
    color: 'var(--text-secondary)',
  }),
  imageAttachment: css({
    position: 'relative',
    width: '64px',
    height: '64px',
    padding: '0',
    overflow: 'hidden',
    borderRadius: '10px',
  }),
  removeImage: css({
    position: 'absolute',
    top: '3px',
    right: '3px',
    padding: '2px',
    margin: '0',
    background: 'var(--raised)',
  }),
  sendButton: cva({
    base: {
      border: '1px solid var(--hairline)',
      borderRadius: '9px',
      padding: '5px 12px',
      background: 'var(--raised)',
      color: 'var(--text)',
      cursor: 'default',
      _focusVisible: { outline: '2px solid var(--accent)' },
    },
  }),
  root: css({
    width: '100%',
    maxWidth: '800px',
    marginInline: 'auto',
    padding: '0 20px 16px',
  }),
  surface: css({
    borderRadius: '18px',
    border: '1px solid var(--hairline)',
    background: 'var(--composer)',
    padding: '10px 14px',
  }),
  input: css({
    width: '100%',
    minHeight: '56px',
    background: 'transparent',
    border: '0',
    color: 'var(--text)',
    font: 'inherit',
  }),
  status: css({ color: 'var(--text-secondary)', fontSize: 'calc(12px * var(--ui-font-scale, 1))', marginTop: '8px' }),
  error: css({ color: 'var(--text-secondary)', fontSize: 'calc(12px * var(--ui-font-scale, 1))', marginTop: '8px' }),
  actions: css({
    display: 'flex',
    justifyContent: 'flex-end',
    gap: '8px',
    marginTop: '8px',
  }),
}

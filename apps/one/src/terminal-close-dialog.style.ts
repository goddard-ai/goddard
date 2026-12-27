import { css, cva } from '../styled-system/css/index.mjs'

export default {
  card: css({
    width: '460px',
    maxWidth: '90%',
    display: 'flex',
    flexDirection: 'column',
    borderRadius: '21px',
    overflow: 'hidden',
    background: 'var(--composer)',
    color: 'var(--text)',
    boxShadow: '0 12px 32px rgba(0,0,0,0.22)',
  }),
  header: css({
    display: 'flex',
    flexDirection: 'column',
    gap: '4px',
    padding: '14px 16px 10px',
  }),
  title: css({ fontSize: 'calc(14px * var(--ui-font-scale, 1))', fontWeight: 400 }),
  description: css({
    color: 'var(--text-secondary)',
    fontSize: 'calc(12.5px * var(--ui-font-scale, 1))',
    lineHeight: 'calc(17px * var(--ui-font-scale, 1))',
  }),
  actions: css({
    display: 'flex',
    flexDirection: 'column',
    gap: '2px',
    marginX: '8px',
    paddingY: '8px',
    borderTop: '1px solid var(--hairline)',
  }),
  action: cva({
    base: {
      display: 'flex',
      alignItems: 'center',
      justifyContent: 'flex-start',
      width: '100%',
      height: '38px',
      paddingX: '10px',
      gap: '10px',
      border: 0,
      borderRadius: '11px',
      fontSize: 'calc(14px * var(--ui-font-scale, 1))',
      color: 'var(--text)',
      background: 'transparent',
      _hover: { background: 'var(--hairline)' },
      _focusVisible: { background: 'var(--selected)', outline: '2px solid var(--accent)' },
    },
  }),
}

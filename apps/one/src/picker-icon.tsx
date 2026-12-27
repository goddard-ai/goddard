export function PickerIcon({
  icon,
  size = 12,
}: {
  icon: 'local' | 'fork' | 'check' | 'next' | 'back' | 'search' | 'branch' | 'plus'
  size?: number
}) {
  if (icon === 'local')
    return (
      <svg
        width={size}
        height={size}
        viewBox="0 0 12 12"
        fill="none"
        stroke="currentColor"
        strokeLinejoin="round"
        aria-hidden="true"
      >
        <g transform="translate(0.998 2)">
          <path d="M0,6.9091 C0,6.87745 0,6.8616 0.000955,6.84825 C0.01426,6.66225 0.162235,6.51425 0.34825,6.50095 C0.36161,6.5 0.377435,6.5 0.409095,6.5 L9.590905,6.5 C9.622555,6.5 9.638405,6.5 9.651755,6.50095 C9.837755,6.51425 9.985755,6.66225 9.999055,6.84825 C10,6.8616 10,6.87745 10,6.9091 C10,6.9935 10,7.2357 9.997455,7.27135 C9.961955,7.7674 9.567405,8.16195 9.071355,8.19745 C9.035705,8.2 8.993505,8.2 8.909105,8.2 L1.09091,8.2 C1.006495,8.2 0.964285,8.2 0.928665,8.19745 C0.43262,8.16195 0.038025,7.7674 0.00255,7.27135 C0,7.2357 0,6.9935 0,6.9091 Z" />
          <path d="M0.75,6.5 L0.75,2.8 C0.75,1.385785 0.75,0.67868 1.18934,0.23934 C1.62868,-0.2 2.33579,-0.2 3.75,-0.2 L6.25,-0.2 C7.664205,-0.2 8.371305,-0.2 8.810655,0.23934 C9.25,0.67868 9.25,1.385785 9.25,2.8 L9.25,6.5" />
        </g>
      </svg>
    )
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      {icon === 'branch' && (
        <>
          <circle cx="18" cy="6" r="3" />
          <circle cx="6" cy="18" r="3" />
        </>
      )}
      {icon === 'search' && <circle cx="11" cy="11" r="8" />}
      <path
        d={
          {
            branch: 'M6 3v12 M18 9a9 9 0 0 1-9 9',
            plus: 'M5 12h14 M12 5v14',
            fork: 'M2 12h9L21 2 M13 2h8v8 M13 14l8 8 M13 22h8v-8',
            check: 'M20 6 9 17l-5-5',
            next: 'm9 6 6 6-6 6',
            back: 'm15 18-6-6 6-6',
            search: 'm21 21-4.35-4.35',
          }[icon]
        }
      />
    </svg>
  )
}

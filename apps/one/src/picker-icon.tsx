export function PickerIcon({
  icon,
  size = 12,
}: {
  icon:
    | 'close'
    | 'folder'
    | 'server'
    | 'star'
    | 'folder-new'
    | 'local'
    | 'fork'
    | 'check'
    | 'next'
    | 'back'
    | 'search'
    | 'branch'
    | 'plus'
  size?: number
}) {
  if (icon === 'folder')
    return (
      <svg
        width={size}
        height={size}
        viewBox="0 0 12 12"
        stroke="currentColor"
        strokeWidth="1"
        fill="none"
        strokeLinecap="round"
        strokeLinejoin="round"
        aria-hidden="true"
      >
        <g
          stroke="none"
          fill="none"
          fillRule="evenodd"
          strokeLinecap="round"
          strokeLinejoin="round"
          strokeWidth="1"
        >
          <g transform="translate(1, 1.5)" stroke="currentColor">
            <path
              d="M10,6.85000818 L10,3.35494282 C10,2.33048619 9.16951381,1.5 8.14505718,1.5 L8.03890551,1.5 L6.05,1.5 C5.7101663,1.50333179 5.39190119,1.33384149 5.205,1.05 L4.8,0.45 C4.61503877,0.169139834 4.30129316,0 3.965,0 L1.81759157,0 L1.71665232,0 C0.768571421,0 7.10542736e-14,0.768571421 7.10542736e-14,1.71665232 L7.10542736e-14,6.90140835 C7.10542736e-14,7.78428614 0.715713862,8.5 1.59859165,8.5 L1.91421906,8.5 L8.21981383,8.5 L8.35000818,8.5 C9.2612735,8.5 10,7.7612735 10,6.85000818 Z"
              strokeWidth="1"
            />
            <path
              d="M2.5,4 L3.67710485,4 L7.95387436,4 L8.2,4 C9.19411255,4 10,4.80588745 10,5.8 L10,6.16435612"
              strokeWidth="1"
            />
          </g>
        </g>
      </svg>
    )
  if (icon === 'server')
    return (
      <svg
        width={size}
        height={size}
        viewBox="0 0 24 24"
        stroke="currentColor"
        strokeWidth="2"
        fill="none"
        strokeLinecap="round"
        strokeLinejoin="round"
        aria-hidden="true"
      >
        <rect x="3" y="4" width="18" height="6" rx="2" />
        <rect x="3" y="14" width="18" height="6" rx="2" />
        <path d="M7 7h.01M7 17h.01" />
      </svg>
    )
  if (icon === 'star')
    return (
      <svg
        width={size}
        height={size}
        viewBox="0 0 24 24"
        stroke="currentColor"
        strokeWidth="2"
        fill="none"
        strokeLinecap="round"
        strokeLinejoin="round"
        aria-hidden="true"
      >
        <path d="m12 2.5 2.9 5.88 6.49.94-4.7 4.58 1.11 6.47L12 17.32l-5.8 3.05 1.11-6.47-4.7-4.58 6.49-.94L12 2.5z" />
      </svg>
    )
  if (icon === 'folder-new')
    return (
      <svg
        width={size}
        height={size}
        viewBox="0 0 56 56"
        stroke="currentColor"
        strokeWidth="1"
        fill="none"
        strokeLinecap="round"
        strokeLinejoin="round"
        aria-hidden="true"
      >
        <path
          fill="currentColor"
          d="M45.556 30.91C51.21 30.91 56 26.18 56 20.466s-4.728-10.443-10.444-10.443c-5.735 0-10.443 4.728-10.443 10.443c0 5.756 4.708 10.444 10.443 10.444M0 42.196c0 4.255 2.18 6.373 6.455 6.373h34.928c3.68 0 5.818-2.138 5.818-6.373v-8.573a11 11 0 0 1-1.645.123c-.575 0-1.11-.04-1.665-.102v8.408c0 2.117-1.15 3.207-3.186 3.207H6.517c-2.056 0-3.207-1.09-3.207-3.228v-16.96h29.788a11.4 11.4 0 0 1-.699-3.104H3.31v-5.18c0-2.036 1.09-3.064 3.043-3.064h4.605c1.357 0 2.18.329 3.228 1.233l1.254 1.028c1.336 1.11 2.426 1.522 4.461 1.522h12.746a12 12 0 0 1 1.234-3.31H20.764c-1.398 0-2.241-.35-3.27-1.213l-1.253-1.049c-1.357-1.13-2.405-1.52-4.44-1.52H5.673C2.076 10.413 0 12.468 0 16.621ZM45.556 27.25c-.72 0-1.336-.493-1.336-1.254V21.72h-3.947a1.273 1.273 0 0 1-1.254-1.254c0-.678.576-1.254 1.254-1.254h3.947v-4.255c0-.782.617-1.275 1.336-1.275s1.337.493 1.337 1.274v4.256h3.947c.678 0 1.254.576 1.254 1.254s-.576 1.254-1.254 1.254h-3.947v4.276c0 .76-.617 1.254-1.337 1.254"
        />
      </svg>
    )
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
            close: 'm6 6 12 12M18 6 6 18',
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

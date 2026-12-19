/** Match the existing desktop's Material Icon Theme filename rules. */
export function fileTypeIcon(name: string): string {
  name = name.toLowerCase()
  if (name.startsWith('readme')) return 'readme'
  if (['license', 'licence', 'copying'].some((prefix) => name.startsWith(prefix)))
    return 'certificate'
  if (name.startsWith('dockerfile') || name.startsWith('compose.')) return 'docker'
  if (name === 'cmakelists.txt' || name.startsWith('cmake.')) return 'cmake'
  if (name === 'makefile' || name.startsWith('makefile.') || name === 'justfile') return 'makefile'
  if (['cargo.toml', 'cargo.lock', 'rust-toolchain.toml'].includes(name)) return 'rust'
  if (['go.mod', 'go.sum', 'go.work'].includes(name)) return 'go'
  if (name === 'pyproject.toml' || name === 'pipfile' || name.startsWith('requirements'))
    return 'python'
  if (['bun.lock', 'bun.lockb', 'bunfig.toml'].includes(name)) return 'bun'
  if (name.startsWith('pnpm-') || name === '.pnpmfile.cjs') return 'pnpm'
  if (name === 'yarn.lock' || name.startsWith('.yarnrc')) return 'yarn'
  if (name === 'package.json') return 'nodejs'
  if (name === 'package-lock.json') return 'npm'
  if (name.startsWith('tsconfig.')) return 'typescript'
  if (name.startsWith('jsconfig.')) return 'javascript'
  if (['.gitignore', '.gitattributes', '.gitmodules', '.gitconfig'].includes(name)) return 'git'
  if (name === '.editorconfig') return 'editorconfig'
  if (name.startsWith('.env')) return 'settings'
  if (name.startsWith('.prettier') || name.startsWith('prettier.config.')) return 'prettier'
  if (name.startsWith('.eslint') || name.startsWith('eslint.config.')) return 'eslint'
  if (name.startsWith('biome.json')) return 'biome'
  if (name.startsWith('.babel') || name.startsWith('babel.config.')) return 'babel'
  if (name.startsWith('.stylelint') || name.startsWith('stylelint.config.')) return 'stylelint'
  if (name.startsWith('vite.config.')) return 'vite'
  if (name.startsWith('vitest.config.') || name.startsWith('vitest.workspace.')) return 'vitest'
  if (name.startsWith('webpack.')) return 'webpack'
  if (name.startsWith('rollup.config.')) return 'rollup'
  if (name.startsWith('next.config.') || name === 'next-env.d.ts') return 'next'
  if (name.startsWith('nuxt.config.') || name === '.nuxtrc') return 'nuxt'
  if (name.startsWith('astro.config.')) return 'astro'
  if (name === 'angular.json' || name.endsWith('.component.ts')) return 'angular'
  if (name === 'nest-cli.json') return 'nest'
  if (name.startsWith('tailwind.config.')) return 'tailwindcss'
  if (name.startsWith('svelte.config.')) return 'svelte'
  if (name.startsWith('vue.config.')) return 'vue'
  if (name === 'firebase.json' || name === '.firebaserc') return 'firebase'
  if (name === 'supabase.toml') return 'supabase'
  if (name.startsWith('prisma.config.')) return 'prisma'
  if (name === 'turbo.json') return 'turborepo'
  if (name.startsWith('deno.json') || name === 'deno.lock') return 'deno'
  if (name === '.gitlab-ci.yml' || name === '.gitlab-ci.yaml') return 'gitlab'
  if (name === 'kustomization.yaml' || name === 'kustomization.yml') return 'kubernetes'
  if (name === 'chart.yaml' || name === 'values.yaml') return 'helm'
  if (name === 'nginx.conf') return 'nginx'
  if (name === '.nvmrc' || name === '.node-version') return 'nodejs'
  if (['build.gradle', 'settings.gradle', 'gradlew', 'gradlew.bat'].includes(name)) return 'gradle'
  if (name.includes('.stories.') || name.includes('.story.')) return 'storybook'
  if (name === 'gemfile' || name === 'gemfile.lock') return 'ruby'
  if (name === 'pom.xml') return 'java'
  const dot = name.lastIndexOf('.')
  const extension = dot > 0 ? name.slice(dot + 1) : ''
  return extensions[extension] ?? 'file'
}

const extensions: Record<string, string> = {}
for (const [icon, names] of Object.entries({
  rust: 'rs',
  javascript: 'js mjs cjs',
  typescript: 'ts mts cts',
  react: 'jsx tsx',
  python: 'py pyi pyw',
  go: 'go',
  c: 'c h m',
  cpp: 'cc cpp cxx hh hpp hxx mm',
  csharp: 'cs',
  swift: 'swift',
  kotlin: 'kt kts',
  java: 'java class',
  ruby: 'rb',
  php: 'php',
  html: 'html htm',
  css: 'css less',
  sass: 'scss sass',
  json: 'json jsonc jsonl',
  yaml: 'yaml yml',
  settings: 'toml ini cfg conf config',
  xml: 'xml xsl plist',
  markdown: 'md mdx markdown',
  console: 'sh bash zsh fish',
  powershell: 'ps1 psm1',
  database: 'sql db sqlite sqlite3 csv xls xlsx',
  image: 'png jpg jpeg gif webp avif ico tiff',
  svg: 'svg',
  pdf: 'pdf',
  audio: 'mp3 wav flac ogg m4a',
  video: 'mp4 mov avi webm mkv',
  zip: 'zip gz tgz bz2 xz 7z rar tar jar',
  webassembly: 'wasm wat',
  svelte: 'svelte',
  vue: 'vue',
  terraform: 'tf tfvars',
  graphql: 'graphql gql',
  lua: 'lua',
  dart: 'dart',
  astro: 'astro',
  coffee: 'coffee cson',
  crystal: 'cr',
  elixir: 'ex exs',
  elm: 'elm',
  erlang: 'erl hrl',
  clojure: 'clj cljs cljc edn',
  haskell: 'hs lhs',
  haxe: 'hx hxml',
  jinja: 'jinja jinja2 j2',
  julia: 'jl',
  ocaml: 'ml mli',
  perl: 'pl pm',
  prisma: 'prisma',
  pug: 'pug jade',
  scala: 'scala sbt sc',
  solidity: 'sol',
  tex: 'tex sty cls',
  xaml: 'xaml',
  zig: 'zig',
  nix: 'nix',
  proto: 'proto',
  diff: 'diff patch',
  exe: 'exe dll so dylib',
  lock: 'lock',
}))
  for (const extension of names.split(' ')) extensions[extension] = icon

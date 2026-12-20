import { describe, expect, it } from 'bun:test'
import { readdirSync, readFileSync, statSync } from 'node:fs'
import { dirname, join, relative, sep } from 'node:path'

/**
 * Icon policy guard.
 *
 * - Functional UI icons must come from the agreed icon library (`@phosphor-icons/react`).
 * - Hand-drawn inline `<svg>` markup is only allowed in `src/components/brand-icons.tsx`,
 *   which holds the GitHub / Google brand marks (official brand resources must not be
 *   recolored or swapped for a library icon).
 * - Vendor / model icons come from the static lobehub assets behind
 *   `src/components/icons/provider-icon.tsx` (see `src/assets/models/ATTRIBUTION.md`).
 */

const SRC_DIR = join(process.cwd(), 'src')

const HAND_DRAWN_SVG_ALLOWLIST = new Set(['components/brand-icons.tsx'])

/** JSX-shaped `<svg …>` / `<svg>` markup (regex and string literals do not match). */
const JSX_SVG_PATTERN = /<svg(\s+[A-Za-z][A-Za-z0-9-]*\s*=|\s*\/?>)/

const APPROVED_ICON_MODULES = new Set([
  '@phosphor-icons/react',
  '@/components/brand-icons',
  '@/components/icons/provider-icon',
  '@/features/artifact/icon-map',
  '@/features/chat/animated-icons',
  '@/features/projects/project-presets',
])

const FORBIDDEN_ICON_PACKAGES = [
  'lucide-react',
  'react-icons',
  '@heroicons/react',
  '@tabler/icons-react',
  '@ant-design/icons',
  '@mui/icons-material',
  '@radix-ui/react-icons',
  'feather-icons',
]

interface SourceFile {
  path: string
  relative: string
  content: string
}

function collectSources(dir: string): SourceFile[] {
  const files: SourceFile[] = []
  for (const entry of readdirSync(dir)) {
    const full = join(dir, entry)
    if (statSync(full).isDirectory()) {
      files.push(...collectSources(full))
      continue
    }
    if (!/\.(ts|tsx)$/.test(entry)) continue
    files.push({ path: full, relative: relative(SRC_DIR, full), content: readFileSync(full, 'utf8') })
  }
  return files
}

const sources = collectSources(SRC_DIR)

function importStatements(content: string): { module: string; names: string }[] {
  const statements: { module: string; names: string }[] = []
  const pattern = /import\s+([^;]*?)\s+from\s+'([^']+)'/g
  let match = pattern.exec(content)
  while (match !== null) {
    statements.push({ module: match[2], names: match[1] })
    match = pattern.exec(content)
  }
  return statements
}

function toPosix(path: string): string {
  return path.split(sep).join('/')
}

/** Normalizes a relative import specifier to the `@/…` alias used by the app. */
function resolveModule(file: SourceFile, module: string): string {
  if (!module.startsWith('.')) return module
  return `@/${toPosix(relative(SRC_DIR, join(dirname(file.path), module)))}`
}

describe('icon library policy', () => {
  it('scans the whole frontend source tree', () => {
    expect(sources.length).toBeGreaterThan(50)
  })

  it('keeps hand-drawn inline SVG inside the brand icon module only', () => {
    const offenders = sources
      .filter((file) => file.relative.endsWith('.tsx') && JSX_SVG_PATTERN.test(file.content))
      .map((file) => toPosix(file.relative))
      .filter((name) => !HAND_DRAWN_SVG_ALLOWLIST.has(name))
    expect(offenders).toEqual([])
  })

  it('never imports icon components from an unapproved module', () => {
    const offenders: string[] = []
    for (const file of sources) {
      for (const statement of importStatements(file.content)) {
        const module = resolveModule(file, statement.module)
        if (APPROVED_ICON_MODULES.has(module)) continue
        const iconNames = statement.names.match(/\b[A-Z][A-Za-z0-9]*Icon\b/g)
        if (iconNames && iconNames.length > 0) {
          offenders.push(`${toPosix(file.relative)} → ${statement.module} (${iconNames.join(', ')})`)
        }
      }
    }
    expect(offenders).toEqual([])
  })

  it('does not pull in a second icon package', () => {
    const offenders = sources.flatMap((file) =>
      FORBIDDEN_ICON_PACKAGES.filter((pkg) =>
        new RegExp(`from '${pkg.replace(/[/@]/g, (c) => `\\${c}`)}'`).test(file.content),
      ).map((pkg) => `${toPosix(file.relative)} → ${pkg}`),
    )
    expect(offenders).toEqual([])
  })

  it('keeps the brand icon module limited to the two official brand marks', () => {
    const brand = readFileSync(join(SRC_DIR, 'components', 'brand-icons.tsx'), 'utf8')
    const exported = [...brand.matchAll(/export function (\w+)\(/g)].map((match) => match[1]).sort()
    expect(exported).toEqual(['GithubIcon', 'GoogleIcon'])
  })

  it('sources every artifact icon from the Phosphor allowlist module', () => {
    const iconMap = readFileSync(join(SRC_DIR, 'features', 'artifact', 'icon-map.ts'), 'utf8')
    const statements = importStatements(iconMap)
    const runtimeModules = statements
      .filter((statement) => !statement.names.trimStart().startsWith('type '))
      .map((statement) => statement.module)
    const typeOnlyModules = statements
      .filter((statement) => statement.names.trimStart().startsWith('type '))
      .map((statement) => statement.module)
    expect(runtimeModules).toEqual(['react', '@phosphor-icons/react'])
    expect(typeOnlyModules).toEqual(['@/lib/contract'])
    expect(iconMap).not.toMatch(/<svg[\s>]/)
  })
})

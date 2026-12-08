import { spawn } from 'node:child_process'
import { createHash } from 'node:crypto'
import { access, mkdir, mkdtemp, readFile, readdir, rm, writeFile } from 'node:fs/promises'
import { createRequire } from 'node:module'
import { isAbsolute, join, relative, resolve, sep } from 'node:path'
import { fileURLToPath } from 'node:url'
import { parseArgs } from 'node:util'

const root = fileURLToPath(new URL('..', import.meta.url))
const require = createRequire(import.meta.url)
const output = join(root, 'coverage')
const include = ['apps/*/src/**/*.{ts,tsx,js,mjs}', 'packages/*/src/**/*.{ts,tsx,js,mjs}']
const exclude = ['**/*.test.*', '**/*.d.ts', '**/node_modules/**', '**/*test-loader*']

function sourcePath(url) {
  if (typeof url !== 'string' || !url.startsWith('file:')) return undefined
  const path = relative(root, fileURLToPath(url)).split(sep).join('/')
  if (!/^(apps|packages)\/[^/]+\/src\/.+\.(ts|tsx|js|mjs)$/.test(path)) return undefined
  if (/(\.test\.|\.d\.ts$|\/node_modules\/|test-loader)/.test(path)) return undefined
  return path
}

async function verifyLineInventory(files) {
  const expected = new Map()
  for (const scope of ['apps', 'packages']) {
    for (const unit of await readdir(join(root, scope), { withFileTypes: true })) {
      if (!unit.isDirectory()) continue
      const src = join(root, scope, unit.name, 'src')
      const entries = await readdir(src, { withFileTypes: true, recursive: true }).catch(error => {
        if (error.code === 'ENOENT') return []
        throw error
      })
      for (const entry of entries) {
        if (!entry.isFile()) continue
        const absolute = join(entry.parentPath, entry.name)
        const file = relative(root, absolute).split(sep).join('/')
        if (!/\.(ts|tsx|js|mjs)$/.test(file) || /(\.test\.|\.d\.ts$|\/node_modules\/|test-loader)/.test(file)) continue
        const source = await readFile(absolute, 'utf8')
        expected.set(file, source.trimEnd().split('\n').length)
      }
    }
  }
  const errors = []
  for (const [file, lineCount] of expected) {
    const measured = files.get(file)
    if (!measured || measured.size !== lineCount || [...measured.keys()].some(line => line > lineCount)) {
      errors.push(`${file} (${measured?.size ?? 0} of ${lineCount} lines)`)
    }
  }
  for (const file of files.keys()) {
    if (!expected.has(file)) errors.push(`${file} (not a workspace source file)`)
  }
  if (errors.length > 0) throw new Error(`Coverage inventory is incomplete or invalid:\n${errors.join('\n')}`)
}

function run(program, args, options = {}) {
  return new Promise((done, reject) => {
    const child = spawn(program, args, { cwd: root, stdio: 'inherit', ...options })
    child.once('error', reject)
    child.once('exit', (code, signal) => {
      if (code === 0) done()
      else reject(new Error(`${program} exited with ${signal ?? code}`))
    })
  })
}

// Two tsx transforms can use the same file URL with different generated offsets
// (for example when loaded as CommonJS and ESM). Merge only after LCOV remaps
// each variant back to original TypeScript lines.
async function partitionRawReports(rawDirectory, work) {
  const variantsByFile = new Map()
  const buckets = []
  for (const entry of await readdir(rawDirectory)) {
    if (!entry.startsWith('coverage-') || !entry.endsWith('.json')) continue
    const report = JSON.parse(await readFile(join(rawDirectory, entry), 'utf8'))
    const partitions = new Map()
    for (const script of report.result ?? []) {
      const path = sourcePath(script.url)
      if (!path) continue
      const map = report['source-map-cache']?.[script.url]
      const fingerprint = map
        ? createHash('sha256').update(JSON.stringify([map.lineLengths, map.data])).digest('hex')
        : 'no-transform'
      const variants = variantsByFile.get(path) ?? new Map()
      if (!variantsByFile.has(path)) variantsByFile.set(path, variants)
      if (!variants.has(fingerprint)) variants.set(fingerprint, variants.size)
      const index = variants.get(fingerprint)
      if (!buckets[index]) {
        buckets[index] = join(work, `variant-${index}`)
        await mkdir(buckets[index])
      }
      const partition = partitions.get(index) ?? { result: [], 'source-map-cache': {} }
      partition.result.push(script)
      if (map) partition['source-map-cache'][script.url] = map
      partitions.set(index, partition)
    }
    for (const [index, partition] of partitions) {
      await writeFile(join(buckets[index], entry), JSON.stringify(partition))
    }
  }
  if (buckets.length === 0) throw new Error('No V8 coverage was collected for workspace source files.')
  return buckets
}

async function readLcov(path, files) {
  let lineHits
  for (const record of (await readFile(path, 'utf8')).split('\n')) {
    if (record.startsWith('SF:')) {
      const filename = record.slice(3).trim()
      const absolute = isAbsolute(filename) ? filename : resolve(root, filename)
      const name = relative(root, absolute).split(sep).join('/')
      lineHits = files.get(name) ?? new Map()
      files.set(name, lineHits)
    } else if (record.startsWith('DA:') && lineHits) {
      const [line, count] = record.slice(3).split(',').map(Number)
      if (!Number.isSafeInteger(line) || line < 1 || !Number.isSafeInteger(count) || count < 0) throw new Error(`Invalid LCOV row: ${record}`)
      lineHits.set(line, Math.max(lineHits.get(line) ?? 0, count))
    } else if (record === 'end_of_record') lineHits = undefined
  }
}

function sumCoverage(files) {
  const modules = {}
  let covered = 0
  let total = 0
  for (const [path, hits] of [...files].sort(([left], [right]) => left.localeCompare(right))) {
    const module = path.split('/').slice(0, 2).join('/')
    const stats = modules[module] ??= { covered: 0, total: 0, files: 0 }
    const executed = [...hits.values()].filter(count => count > 0).length
    stats.files += 1
    stats.total += hits.size
    stats.covered += executed
    covered += executed
    total += hits.size
  }
  if (total === 0) throw new Error('Coverage report has no source lines.')
  return { covered, total, files: files.size, modules }
}

function writeLcov(files) {
  return [...files].sort(([left], [right]) => left.localeCompare(right)).map(([file, rows]) => [
    'TN:', `SF:${file}`,
    ...[...rows].sort(([left], [right]) => left - right).map(([line, count]) => `DA:${line},${count}`),
    `LF:${rows.size}`,
    `LH:${[...rows.values()].filter(count => count > 0).length}`,
    'end_of_record',
  ].join('\n')).join('\n') + '\n'
}

const { values } = parseArgs({ options: { lines: { type: 'string' }, raw: { type: 'string' } } })
const threshold = values.lines === undefined ? undefined : Number(values.lines)
if (threshold !== undefined && (!values.lines?.trim() || !Number.isFinite(threshold) || threshold < 0 || threshold > 100)) {
  throw new Error('--lines must be a number between 0 and 100.')
}
if (values.raw && threshold !== undefined) throw new Error('A coverage gate must run fresh tests, not replay raw coverage.')
await mkdir(output, { recursive: true })
const work = await mkdtemp(join(output, '.run-'))
try {
  const raw = values.raw ? resolve(values.raw) : join(work, 'raw')
  if (!values.raw) {
    await mkdir(raw)
    const packageManager = process.env.npm_execpath
    if (!packageManager) throw new Error('Run via pnpm test:coverage so the workspace package manager is known.')
    await access(packageManager)
    await run(process.execPath, [packageManager, 'test'], { env: { ...process.env, NODE_V8_COVERAGE: raw } })
  }
  const c8 = require.resolve('c8/bin/c8.js')
  const buckets = await partitionRawReports(raw, work)
  const files = new Map()
  for (const [index, bucket] of buckets.entries()) {
    const reports = join(work, `reports-${index}`)
    const args = [
      c8, 'report', ...include.flatMap(glob => ['--include', glob]), ...exclude.flatMap(glob => ['--exclude', glob]),
      '--exclude-after-remap', '--temp-directory', bucket, '--reports-dir', reports, '--reporter=lcovonly',
    ]
    if (index === 0) args.push('--all', '--src', 'apps', '--src', 'packages')
    await run(process.execPath, args)
    await readLcov(join(reports, 'lcov.info'), files)
  }
  await verifyLineInventory(files)
  const result = sumCoverage(files)
  await writeFile(join(output, 'line-summary.json'), JSON.stringify(result, null, 2) + '\n')
  await writeFile(join(output, 'lcov.info'), writeLcov(files))
  for (const [name, { covered, total }] of Object.entries(result.modules)) {
    console.log(`${name.padEnd(25)} ${(covered * 100 / total).toFixed(2)}%  (${covered}/${total})`)
  }
  const pct = result.covered * 100 / result.total
  console.log(`Total: ${pct.toFixed(2)}% (${result.covered}/${result.total} lines; ${result.files} files)`)
  if (threshold !== undefined && pct < threshold) {
    console.error(`Line coverage below the required ${threshold}%.`)
    process.exitCode = 1
  }
} finally {
  await rm(work, { recursive: true, force: true })
}

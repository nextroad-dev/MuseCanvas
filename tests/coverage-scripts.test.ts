import { afterEach, describe, expect, test } from 'bun:test'
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { tmpdir } from 'node:os'

const FRONTEND_SCRIPT = join(process.cwd(), 'scripts/check-frontend-coverage.mjs')
const RUST_SCRIPT = join(process.cwd(), 'scripts/check-rust-coverage.mjs')

const tempDirs: string[] = []

function makeTempDir(): string {
  const dir = mkdtempSync(join(tmpdir(), 'musecanvas-coverage-script-'))
  tempDirs.push(dir)
  return dir
}

function writeFile(path: string, content: string): string {
  writeFileSync(path, content)
  return path
}

function runScript(script: string, args: string[]) {
  const result = Bun.spawnSync({
    cmd: [process.execPath, script, ...args],
    stdout: 'pipe',
    stderr: 'pipe',
    cwd: process.cwd(),
  })
  return {
    exitCode: result.exitCode,
    stdout: result.stdout.toString(),
    stderr: result.stderr.toString(),
  }
}

function frontendLcov(records: string): string {
  return records
    .trim()
    .split('\n')
    .join('\n')
}

function rustLcov(records: string): string {
  return records
    .trim()
    .split('\n')
    .join('\n')
}

afterEach(() => {
  for (const dir of tempDirs.splice(0)) {
    rmSync(dir, { recursive: true, force: true })
  }
})

describe('scripts/check-frontend-coverage.mjs CLI', () => {
  test('prints usage for --help and -h', () => {
    for (const flag of ['--help', '-h']) {
      const result = runScript(FRONTEND_SCRIPT, [flag])
      expect(result.exitCode).toBe(0)
      expect(result.stdout).toContain('Usage: bun scripts/check-frontend-coverage.mjs')
      expect(result.stdout).toContain('--min-lines=<n>')
      expect(result.stdout).toContain('--min-funcs=<n>')
    }
  })

  test('rejects unknown options and positional arguments', () => {
    const unknown = runScript(FRONTEND_SCRIPT, ['--nope'])
    expect(unknown.exitCode).toBe(1)
    expect(unknown.stderr).toContain('unknown option "--nope"')

    const extra = runScript(FRONTEND_SCRIPT, ['a.info', 'b.info'])
    expect(extra.exitCode).toBe(1)
    expect(extra.stderr).toContain('unexpected extra argument "b.info"')
  })

  test('validates threshold flag syntax and range', () => {
    for (const flag of ['--min-lines', '--min-funcs']) {
      const missing = runScript(FRONTEND_SCRIPT, [flag])
      expect(missing.exitCode).toBe(1)
      expect(missing.stderr).toContain(`${flag} requires a value`)
    }

    const cases: Array<[string, string, string]> = [
      ['--min-lines=', '--min-lines', ''],
      ['--min-lines=abc', '--min-lines', 'abc'],
      ['--min-lines=-1', '--min-lines', '-1'],
      ['--min-lines=101', '--min-lines', '101'],
      ['--min-funcs=', '--min-funcs', ''],
      ['--min-funcs=nan', '--min-funcs', 'nan'],
      ['--min-funcs=100.1', '--min-funcs', '100.1'],
    ]
    for (const [arg, flag, raw] of cases) {
      const result = runScript(FRONTEND_SCRIPT, [arg])
      expect(result.exitCode).toBe(1)
      expect(result.stderr).toContain(`${flag} must be a number between 0 and 100 (got "${raw}")`)
    }

    const spaceMissing = runScript(FRONTEND_SCRIPT, ['--min-lines', '--min-funcs=10'])
    expect(spaceMissing.exitCode).toBe(1)
    expect(spaceMissing.stderr).toContain('--min-lines must be a number between 0 and 100')
  })

  test('reports a missing lcov file', () => {
    const result = runScript(FRONTEND_SCRIPT, [join(tmpdir(), 'missing-coverage-file.info')])
    expect(result.exitCode).toBe(1)
    expect(result.stderr).toContain('lcov file not found:')
  })

  test('reports when no src TypeScript coverage records match', () => {
    const dir = makeTempDir()
    const lcov = writeFile(
      join(dir, 'empty.info'),
      [
        'SF:tests/src/ignored.ts',
        'LF:10',
        'LH:10',
        'end_of_record',
        'SF:src/lib/mock-api.ts',
        'LF:10',
        'LH:10',
        'end_of_record',
        'SF:src/styles/globals.css',
        'LF:10',
        'LH:10',
        'end_of_record',
        'SF:node_modules/pkg/src/index.ts',
        'LF:10',
        'LH:10',
        'end_of_record',
        'SF:README.md',
        'LF:10',
        'LH:10',
        'end_of_record',
      ].join('\n'),
    )
    const result = runScript(FRONTEND_SCRIPT, [lcov])
    expect(result.exitCode).toBe(1)
    expect(result.stderr).toContain('no matching src/**/*.ts(x) coverage records found')
  })

  test('parses relative, absolute, Windows, and fallback records and passes thresholds', () => {
    const dir = makeTempDir()
    const lcov = writeFile(
      join(dir, 'pass.info'),
      frontendLcov(`
SF:src/a.ts
LF:10
LH:10
FNF:2
FNH:2
DA:1,1
DA:2,0
end_of_record
SF:${join(dir, 'repo/src/deep/b.tsx').replace(/\//g, '\\')}
LF:10
LH:8
FNF:2
FNH:1
end_of_record
SF:/absolute/prefix/project/src/c.ts
DA:1,1
DA:2,1
DA:3,0
end_of_record
LF:99
LH:99
end_of_record
SF:src/ignored.css
LF:1
LH:0
end_of_record
SF:src/lib/mock-api.ts
LF:1
LH:0
end_of_record
SF:src/d.ts
LF:4
LH:4
FNF:1
FNH:1
end_of_record
`),
    )
    const result = runScript(FRONTEND_SCRIPT, [lcov, '--min-lines=80', '--min-funcs', '70'])
    expect(result.exitCode).toBe(0)
    expect(result.stdout).toContain('Files:      4')
    expect(result.stdout).toContain('Lines:      24/27 (88.89%) — threshold 80.00% PASS')
    expect(result.stdout).toContain('Functions:  4/5 (80.00%) — threshold 70.00% PASS')
    expect(result.stdout).toContain('Lowest line coverage files (top 4):')
    expect(result.stdout).toContain('src/deep/b.tsx')
    expect(result.stdout).toContain('src/c.ts')
    expect(result.stdout).toContain('src/d.ts')
    expect(result.stdout).toContain('src/a.ts')
    expect(result.stdout).toContain('Frontend coverage gate passed.')
  })

  test('fails with line-only, function-only, and combined threshold messages', () => {
    const dir = makeTempDir()
    const lcov = writeFile(
      join(dir, 'fail.info'),
      frontendLcov(`
SF:src/a.ts
LF:10
LH:5
FNF:4
FNH:2
end_of_record
`),
    )

    const lines = runScript(FRONTEND_SCRIPT, [lcov, '--min-lines=80', '--min-funcs=40'])
    expect(lines.exitCode).toBe(1)
    expect(lines.stdout).toContain('Lines:      5/10 (50.00%) — threshold 80.00% FAIL')
    expect(lines.stderr).toContain('line coverage 50.00% is below threshold 80.00%')

    const funcs = runScript(FRONTEND_SCRIPT, [lcov, '--min-lines=40', '--min-funcs=80'])
    expect(funcs.exitCode).toBe(1)
    expect(funcs.stderr).toContain('function coverage 50.00% is below threshold 80.00%')

    const both = runScript(FRONTEND_SCRIPT, [lcov, '--min-lines=99', '--min-funcs=99'])
    expect(both.exitCode).toBe(1)
    expect(both.stderr).toContain('line coverage 50.00% is below threshold 99.00%')
    expect(both.stderr).toContain('function coverage 50.00% is below threshold 99.00%')
  })

  test('tolerates malformed records and defaults LF/FNF to DA counts', () => {
    const dir = makeTempDir()
    const lcov = writeFile(
      join(dir, 'fallback.info'),
      frontendLcov(`
NOISE_BEFORE_RECORD
SF:src/a.ts
LF:not-a-number
LH:not-a-number
FNF:bad
FNH:bad
DA:1,1
DA:2,0
end_of_record
`),
    )
    const result = runScript(FRONTEND_SCRIPT, [lcov, '--min-lines=50', '--min-funcs=0'])
    expect(result.exitCode).toBe(0)
    expect(result.stdout).toContain('Lines:      1/2 (50.00%)')
  })

  test('uses the default coverage path when no positional argument is given', () => {
    const result = runScript(FRONTEND_SCRIPT, ['--min-lines=0', '--min-funcs=0'])
    // If a previous full run produced coverage/lcov.info this may pass; otherwise it
    // must still surface the deterministic missing-file error rather than throw.
    if (result.exitCode === 0) {
      expect(result.stdout).toContain('Frontend coverage summary')
    } else {
      expect(result.stderr).toContain('lcov file not found: coverage/lcov.info')
    }
  })
})

describe('scripts/check-rust-coverage.mjs CLI', () => {
  function makeRustFixture(files: Record<string, string>) {
    const root = makeTempDir()
    const src = join(root, 'src')
    for (const [rel, content] of Object.entries(files)) {
      const full = join(src, rel)
      mkdirSync(join(full, '..'), { recursive: true })
      writeFileSync(full, content)
    }
    return { root, src }
  }

  test('prints usage for --help and -h', () => {
    for (const flag of ['--help', '-h']) {
      const result = runScript(RUST_SCRIPT, [flag])
      expect(result.exitCode).toBe(0)
      expect(result.stdout).toContain('Usage: bun scripts/check-rust-coverage.mjs')
      expect(result.stdout).toContain('--src-root=<dir>')
      expect(result.stdout).toContain('--min-lines=<n>')
    }
  })

  test('validates options', () => {
    const unknown = runScript(RUST_SCRIPT, ['--bad'])
    expect(unknown.exitCode).toBe(1)
    expect(unknown.stderr).toContain('unknown option "--bad"')

    const missingRoot = runScript(RUST_SCRIPT, ['--src-root'])
    expect(missingRoot.exitCode).toBe(1)
    expect(missingRoot.stderr).toContain('--src-root requires a directory')

    const emptyRoot = runScript(RUST_SCRIPT, ['--src-root='])
    expect(emptyRoot.exitCode).toBe(1)
    expect(emptyRoot.stderr).toContain('--src-root requires a directory')

    const missingThreshold = runScript(RUST_SCRIPT, ['--min-lines'])
    expect(missingThreshold.exitCode).toBe(1)
    expect(missingThreshold.stderr).toContain('--min-lines requires a value')

    const badThreshold = runScript(RUST_SCRIPT, ['--min-lines=abc'])
    expect(badThreshold.exitCode).toBe(1)
    expect(badThreshold.stderr).toContain('--min-lines must be a number between 0 and 100 (got "abc")')

    const extra = runScript(RUST_SCRIPT, ['a.info', 'b.info'])
    expect(extra.exitCode).toBe(1)
    expect(extra.stderr).toContain('unexpected extra argument "b.info"')
  })

  test('reports missing lcov, missing src root, and zero production coverage', () => {
    const missing = runScript(RUST_SCRIPT, [join(tmpdir(), 'no-rust.info')])
    expect(missing.exitCode).toBe(1)
    expect(missing.stderr).toContain('lcov file not found:')

    const dir = makeTempDir()
    const lcov = writeFile(join(dir, 'empty.info'), '')
    const missingRoot = runScript(RUST_SCRIPT, [lcov, `--src-root=${join(dir, 'absent')}`])
    expect(missingRoot.exitCode).toBe(1)
    expect(missingRoot.stderr).toContain('src root not found:')

    const emptyRoot = join(dir, 'empty-src')
    mkdirSync(emptyRoot)
    const noLines = runScript(RUST_SCRIPT, [lcov, `--src-root=${emptyRoot}`])
    expect(noLines.exitCode).toBe(1)
    expect(noLines.stderr).toContain('no local production Rust coverage lines found')
  })

  test('covers production files, path variants, fallback records, exclusions, and lowest sorting', () => {
    const { root, src } = makeRustFixture({
      'main.rs': 'fn main() { println!("ok") }\n',
      'lib.rs': 'pub fn lib() { let _ = 1; }\n',
      'bin/musecanvas_pyworker.rs': 'fn main() {}\n',
      'tests.rs': '#[test] fn t() {}\n',
      'nested/tests.rs': '#[test] fn t2() {}\n',
      'feature.rs': [
        'pub fn live() { let x = 1; }',
        '#[cfg(test)]',
        'mod tests {',
        '  #[test]',
        '  fn inner() { assert_eq!(1, 1); }',
        '}',
        'pub fn after() -> i32 { 2 }',
      ].join('\n'),
      'tricky.rs': [
        '// line comment with cfg(test)',
        '/* outer /* nested */ still comment */',
        'pub fn tricky() {',
        '  let _s = r#"raw " string # hidden"#;',
        '  let _b = br##"raw bytes "#"##;',
        '  let _c = c"c string \\" quote";',
        '  let _esc = "escaped \\" quote";',
        '  let _ch = \'\\n\';',
        '  let _ch2 = \'a\';',
        "  let _lt: &'static str = \"ok\";",
        '  let _num = 12345u64;',
        '  let _p = "tail";',
        '}',
        '#[cfg(test)]',
        '#[allow(dead_code)]',
        'fn hidden_single() -> i32 { 1 }',
        '#[cfg(test)]',
        'mod trailing;',
        'pub fn final_line() {}',
      ].join('\n'),
    })
    const lcov = writeFile(
      join(root, 'rust.info'),
      rustLcov(`
SF:${src}/main.rs
DA:1,1
end_of_record
SF:src/lib.rs
DA:1,1
DA:2,0
end_of_record
SF:C:\\repo\\src\\bin\\musecanvas_pyworker.rs
DA:1,0
end_of_record
SF:src/tests.rs
DA:1,0
end_of_record
SF:/any/prefix/src/feature.rs
DA:1,1
DA:2,0
DA:3,0
DA:4,0
DA:5,0
DA:6,0
DA:7,1
end_of_record
SF:${src.replace(/\//g, '\\')}\\tricky.rs
DA:1,1
DA:3,1
DA:10,0
DA:11,0
DA:12,1
DA:15,0
DA:18,0
DA:19,0
DA:21,1
end_of_record
SF:${join(root, 'not-a-source.rs')}
DA:1,1
end_of_record
`),
    )

    const result = runScript(RUST_SCRIPT, [lcov, `--src-root=${src}`, '--min-lines=60'])
    expect(result.exitCode).toBe(0)
    expect(result.stdout).toContain('Rust coverage summary')
    expect(result.stdout).toContain('Production files:    4')
    expect(result.stdout).toContain('Threshold (lines):   60.00% PASS')
    expect(result.stdout).toContain('Lowest line coverage production files')
    expect(result.stdout).toContain('src-tauri/src/')
    expect(result.stdout).toContain('Rust coverage gate passed.')
  })

  test('fails when Rust line coverage is below the threshold', () => {
    const { root, src } = makeRustFixture({
      'one.rs': 'pub fn one() {}\n#[cfg(test)]\nmod tests { #[test] fn t() {} }\n',
    })
    const lcov = writeFile(
      join(root, 'rust-fail.info'),
      rustLcov(`
SF:${src}/one.rs
DA:1,0
DA:2,0
DA:3,0
end_of_record
`),
    )
    const result = runScript(RUST_SCRIPT, [lcov, `--src-root=${src}`, '--min-lines=100'])
    expect(result.exitCode).toBe(1)
    expect(result.stdout).toContain('Threshold (lines):   100.00% FAIL')
    expect(result.stderr).toContain('line coverage 0.00% is below threshold 100.00%')
  })

  test('handles cfg(test) items with unusual terminators and multiple attributes', () => {
    const { root, src } = makeRustFixture({
      'odd.rs': [
        '#[cfg(test)]',
        '#[allow(dead_code)]',
        '#[doc = "x"]',
        'struct Hidden { value: i32 }',
        'pub fn visible() -> i32 { 7 }',
        '#[cfg(test)]',
        'mod attr_only { #[test] fn t() {} }',
        '#[cfg(test)]',
        'const HIDDEN: usize = 1;',
        'pub fn visible2() -> i32 { 8 }',
        '#[cfg(test)]',
        'fn unclosed(',
        'pub fn after_unclosed() -> i32 { 9 }',
      ].join('\n'),
    })
    const lcov = writeFile(
      join(root, 'odd.info'),
      rustLcov(`
SF:src/odd.rs
DA:1,0
DA:4,0
DA:5,1
DA:7,0
DA:9,0
DA:10,1
DA:13,0
end_of_record
`),
    )
    const result = runScript(RUST_SCRIPT, [lcov, `--src-root=${src}`, '--min-lines=0'])
    expect(result.exitCode).toBe(0)
    expect(result.stdout).toContain('Rust coverage gate passed.')
  })
})

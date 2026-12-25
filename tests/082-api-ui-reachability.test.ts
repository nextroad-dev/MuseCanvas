/**
 * Pass-3 Gate: Every new exported function added to `src/lib/api.ts` since baseline `61fa7f4`
 * must be reachable from production UI (`src` `.tsx` files or `src/state/store.ts`), NOT only from
 * `api.ts`, `mock-api.ts`, `mock-workspace-082.ts`, `contract.ts`, or `backend.ts`.
 */
import { describe, expect, test } from 'bun:test'
import { execSync } from 'node:child_process'
import { existsSync, readFileSync } from 'node:fs'
import { join } from 'node:path'

const ROOT = join(import.meta.dir, '..')

function extractExportedFunctions(src: string): string[] {
  const names: string[] = []
  for (const line of src.split(/\r?\n/)) {
    const m = line.match(/^export\s+(?:async\s+)?(?:function|const)\s+([a-zA-Z0-9_]+)/)
    if (m) names.push(m[1])
  }
  return [...new Set(names)]
}

describe('082 · 全量 api.ts 新增方法生产 UI 可达性门禁', () => {
  test('所有新增导出 API 方法均在生产前端 UI (.tsx 或 store.ts) 中真实调用', () => {
    const oldSrc = execSync('git show 61fa7f4:src/lib/api.ts', { cwd: ROOT, encoding: 'utf8' })
    const newSrc = readFileSync(join(ROOT, 'src/lib/api.ts'), 'utf8')
    const oldSet = new Set(extractExportedFunctions(oldSrc))
    const added = extractExportedFunctions(newSrc).filter((n) => !oldSet.has(n))
    expect(added.length).toBeGreaterThanOrEqual(100)

    // New production files must be checked before they are staged, too.
    const prodFiles = [...new Set(execSync('git ls-files -z --cached --others --exclude-standard -- src/', { cwd: ROOT, encoding: 'utf8' })
      .split('\0'))]
      .filter(
        (f) =>
          Boolean(f) &&
          (f.endsWith('.tsx') || f === 'src/state/store.ts' || f === 'src/features/artifact/export-client.ts'),
      )

    const prodCorpus = prodFiles.filter((f) => existsSync(join(ROOT, f))).map((f) => readFileSync(join(ROOT, f), 'utf8')).join('\n')
    const unreachable = added.filter((fn) => !new RegExp(`\\b${fn}\\b`).test(prodCorpus))
    expect(unreachable).toEqual([])
  })
})

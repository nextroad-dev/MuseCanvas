#!/usr/bin/env bun
import { spawnSync } from 'node:child_process'
import { projectRoot, readBuildOptions, stagePyworker } from './stage-pyworker.mjs'

export function defaultBundles(target) {
  if (target.includes('windows')) return 'nsis'
  if (target.includes('apple-darwin')) return 'dmg'
  if (target.includes('linux')) return 'deb,appimage'
  return undefined
}

if (import.meta.main) {
  try {
    const args = process.argv.slice(2)
    if (args.includes('--help') || args.includes('-h')) {
      const result = spawnSync(process.execPath, ['run', 'tauri', 'build', '--help'], { cwd: projectRoot, stdio: 'inherit' })
      process.exit(result.status ?? 1)
    }
    const options = readBuildOptions(args)
    const plan = stagePyworker(options)
    const defaults = []
    if (!options.target) defaults.push('--target', plan.target)
    if (!args.some(arg => arg === '--no-bundle' || arg === '--bundles' || arg === '-b' || arg.startsWith('--bundles='))) {
      const bundles = defaultBundles(plan.target)
      if (bundles) defaults.push('--bundles', bundles)
    }
    const result = spawnSync(process.execPath, ['run', 'tauri', 'build', '--config', 'src-tauri/tauri.release.conf.json', ...defaults, ...args], { cwd: projectRoot, stdio: 'inherit' })
    if (result.error) throw result.error
    process.exitCode = result.status ?? 1
  } catch (error) { console.error(error.message); process.exitCode = 1 }
}

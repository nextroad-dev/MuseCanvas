#!/usr/bin/env bun
import { spawnSync } from 'node:child_process'
import { chmodSync, copyFileSync, existsSync, mkdirSync } from 'node:fs'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

export const projectRoot = resolve(dirname(fileURLToPath(import.meta.url)), '..')

export function readBuildOptions(args) {
  let target
  let profile = 'release'
  for (let i = 0; i < args.length; i++) {
    const arg = args[i]
    if (arg === '--debug' || arg === '-d') profile = 'dev'
    if (arg === '--target' || arg === '-t' || arg === '--profile') {
      const value = args[++i]
      if (!value || value.startsWith('-')) throw new Error(`${arg} requires a value`)
      if (arg === '--profile') profile = value
      else target = value
    } else if (arg.startsWith('--target=')) target = arg.slice('--target='.length)
    else if (arg.startsWith('--profile=')) profile = arg.slice('--profile='.length)
  }
  if (target !== undefined && !/^[a-zA-Z0-9_-]+$/.test(target)) throw new Error('Invalid Rust target triple')
  if (!/^[a-zA-Z0-9_-]+$/.test(profile)) throw new Error('Invalid Cargo profile')
  return { target, profile }
}

export function sidecarPlan({ target, profile = 'release', targetDirectory, root = projectRoot }) {
  if (!target) throw new Error('A Rust target triple is required')
  const extension = target.includes('windows') ? '.exe' : ''
  const profileDirectory = profile === 'dev' ? 'debug' : profile
  const triples = target === 'universal-apple-darwin'
    ? ['aarch64-apple-darwin', 'x86_64-apple-darwin'] : [target]
  return {
    target, profile,
    sources: triples.map(triple => join(targetDirectory, triple, profileDirectory, `musecanvas_pyworker${extension}`)),
    destination: join(root, 'src-tauri', 'binaries', `musecanvas_pyworker-${target}${extension}`),
    commands: triples.map(triple => ['cargo', 'build', '--manifest-path', join(root, 'src-tauri', 'Cargo.toml'), '--locked', '--profile', profile, '--target', triple, '--bin', 'musecanvas_pyworker']),
  }
}

function run(command, capture = false) {
  const result = spawnSync(command[0], command.slice(1), {
    cwd: projectRoot, stdio: capture ? ['ignore', 'pipe', 'inherit'] : 'inherit', encoding: 'utf8',
  })
  if (result.error) throw result.error
  if (result.status !== 0) throw new Error(`${command[0]} failed (${result.status ?? result.signal})`)
  return result.stdout
}

export function hostTarget() {
  const target = run(['rustc', '-vV'], true).match(/^host: (.+)$/m)?.[1]
  if (!target) throw new Error('rustc did not report a host target')
  return target
}

export function stagePyworker(options = {}) {
  const target = options.target ?? hostTarget()
  const runtime = join(projectRoot, 'src-tauri', 'resources', 'python-wasm', 'cpython-3.15.3')
  for (const entry of ['python.wasm', 'LICENSE', 'lib']) {
    if (!existsSync(join(runtime, entry))) throw new Error(`Missing bundled Python resource: ${entry}`)
  }
  // Cargo owns target-directory resolution, including CARGO_TARGET_DIR/config.
  const metadata = JSON.parse(run(['cargo', 'metadata', '--manifest-path', join(projectRoot, 'src-tauri', 'Cargo.toml'), '--locked', '--no-deps', '--format-version', '1'], true))
  const plan = sidecarPlan({ ...options, target, targetDirectory: metadata.target_directory })
  console.log(`Building Python sidecar: ${target} (${plan.profile})`)
  for (const command of plan.commands) run(command)
  mkdirSync(dirname(plan.destination), { recursive: true })
  if (plan.sources.length === 1) copyFileSync(plan.sources[0], plan.destination)
  else run(['lipo', '-create', ...plan.sources, '-output', plan.destination])
  if (!target.includes('windows')) chmodSync(plan.destination, 0o755)
  console.log(`Staged Python sidecar: ${plan.destination}`)
  return plan
}

if (import.meta.main) {
  try { stagePyworker(readBuildOptions(process.argv.slice(2))) }
  catch (error) { console.error(error.message); process.exitCode = 1 }
}

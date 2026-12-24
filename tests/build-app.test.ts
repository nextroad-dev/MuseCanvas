import { describe, expect, test } from 'bun:test'
import { join } from 'node:path'
import { readBuildOptions, sidecarPlan } from '../scripts/stage-pyworker.mjs'
import { defaultBundles } from '../scripts/build-app.mjs'

describe('desktop release sidecar build plan', () => {
  test('matches target and profile flags forwarded to Tauri', () => {
    expect(readBuildOptions([])).toEqual({ target: undefined, profile: 'release' })
    expect(readBuildOptions(['--target', 'x86_64-pc-windows-msvc', '--debug'])).toEqual({ target: 'x86_64-pc-windows-msvc', profile: 'dev' })
    expect(readBuildOptions(['-t', 'aarch64-apple-darwin', '--', '--profile', 'candidate'])).toEqual({ target: 'aarch64-apple-darwin', profile: 'candidate' })
    expect(readBuildOptions(['--target=x86_64-unknown-linux-gnu', '--profile=release'])).toEqual({ target: 'x86_64-unknown-linux-gnu', profile: 'release' })
    expect(() => readBuildOptions(['--target'])).toThrow('requires a value')
    expect(() => readBuildOptions(['--target=../../other'])).toThrow('Invalid Rust target')
  })

  test('stages the executable from Cargo target directory with platform name', () => {
    const plan = sidecarPlan({ target: 'x86_64-pc-windows-msvc', profile: 'dev', targetDirectory: '/isolated/target', root: '/project' })
    expect(plan.sources).toEqual([join('/isolated/target', 'x86_64-pc-windows-msvc', 'debug', 'musecanvas_pyworker.exe')])
    expect(plan.destination).toBe(join('/project', 'src-tauri', 'binaries', 'musecanvas_pyworker-x86_64-pc-windows-msvc.exe'))
    expect(plan.commands[0]).toEqual(['cargo', 'build', '--manifest-path', join('/project', 'src-tauri', 'Cargo.toml'), '--locked', '--profile', 'dev', '--target', 'x86_64-pc-windows-msvc', '--bin', 'musecanvas_pyworker'])
    const linux = sidecarPlan({ target: 'x86_64-unknown-linux-gnu', targetDirectory: '/target', root: '/project' })
    expect(linux.sources[0]).toBe(join('/target', 'x86_64-unknown-linux-gnu', 'release', 'musecanvas_pyworker'))
  })

  test('universal macOS sidecar combines both matching architecture builds', () => {
    const plan = sidecarPlan({ target: 'universal-apple-darwin', targetDirectory: '/target', root: '/project' })
    expect(plan.sources).toEqual([join('/target', 'aarch64-apple-darwin', 'release', 'musecanvas_pyworker'), join('/target', 'x86_64-apple-darwin', 'release', 'musecanvas_pyworker')])
    expect(plan.commands.map(command => command[command.indexOf('--target') + 1])).toEqual(['aarch64-apple-darwin', 'x86_64-apple-darwin'])
    expect(plan.destination).toBe(join('/project', 'src-tauri', 'binaries', 'musecanvas_pyworker-universal-apple-darwin'))
    expect(defaultBundles('x86_64-unknown-linux-gnu')).toBe('deb,appimage')
    expect(defaultBundles('aarch64-apple-darwin')).toBe('dmg')
    expect(defaultBundles('x86_64-pc-windows-msvc')).toBe('nsis')
  })
})

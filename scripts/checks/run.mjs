import { execFileSync } from 'node:child_process'
import { writeFileSync } from 'node:fs'
import { parseArgs } from 'node:util'

import { frontendScope } from './frontend.mjs'
import { changedPaths, pendingPaths, runPush, stagedPaths } from './hooks.mjs'
import {
  checkBoundaries,
  checkPlatforms,
  isRustInput,
  plan,
  workspace,
} from './rust.mjs'

function make(...task) {
  execFileSync('cargo', ['make', ...task], { stdio: 'inherit' })
}

function requireCrate(members, name) {
  const result = plan(members, [], { package: name })
  if (!result.crates.includes(name))
    throw new Error(`Expected a workspace package under crates/, got: ${name}`)
  if (result.unavailable.length) throw new Error(`${name} requires Linux`)
}

function main(action, args) {
  if (action === 'frontend-scope') {
    if (args.length !== 1) throw new Error('Expected one base revision')
    console.log(frontendScope(changedPaths(args[0], 'HEAD')) ?? 'none')
    return
  }
  if (action === 'format-staged') {
    const paths = stagedPaths().filter(
      (path) => isRustInput(path) && path.endsWith('.rs'),
    )
    if (paths.length)
      make(plan(workspace(), paths).formatTask.replace(/-check$/, ''))
    return
  }
  if (action === 'pre-push') {
    return runPush(process.env.CVR_PUSH_REMOTE, (checks, isolated) => {
      if (isolated && (checks.contract || checks.frontend))
        execFileSync(
          'pnpm',
          ['install', '--frozen-lockfile', '--ignore-scripts'],
          {
            stdio: 'inherit',
            shell: process.platform === 'win32',
          },
        )
      if (checks.contract) make('contract-check')
      if (checks.rust.length) validate(plan(workspace(), checks.rust))
      if (checks.frontend)
        make(
          '--allow-private',
          checks.frontend === 'full' ? 'frontend-check' : 'knip-check',
        )
    })
  }
  const members = workspace()
  if (['check', 'clippy', 'test'].includes(action)) {
    if (args.length !== 1) throw new Error('Expected one JSON package array')
    const packages = JSON.parse(args[0])
    if (
      !Array.isArray(packages) ||
      packages.length === 0 ||
      packages.some((pkg) => typeof pkg !== 'string') ||
      new Set(packages).size !== packages.length
    )
      throw new Error('Expected a nonempty array of unique package names')
    for (const pkg of packages) requireCrate(members, pkg)
    runPackages(packages, `crate-${action}`)
    return
  }
  if (action === 'boundaries') {
    checkBoundaries(members)
    checkPlatforms(members)
    return
  }
  if (action === 'input') {
    if (args.length !== 1) throw new Error('Expected exactly one crate name')
    requireCrate(members, args[0])
    return
  }
  const { values } = parseArgs({
    args,
    options: {
      base: { type: 'string' },
      head: { type: 'string' },
      all: { type: 'boolean' },
      package: { type: 'string' },
      ...(action === 'scope'
        ? { output: { type: 'string' }, deep: { type: 'boolean' } }
        : { 'dry-run': { type: 'boolean' } }),
    },
  })
  const { base, head, all, package: name, output } = values
  const range = base !== undefined || head !== undefined
  if (
    (range && (!base || !head)) ||
    [range, all, name !== undefined].filter(Boolean).length > 1
  )
    throw new Error('Use --base REV --head REV, --all or --package NAME')
  const paths = range
    ? changedPaths(base, head)
    : all || name !== undefined
      ? []
      : pendingPaths()
  const result = plan(members, paths, values)
  if (action === 'crates' && name !== undefined) requireCrate(members, name)
  if (action === 'scope') {
    const json = JSON.stringify(result)
    if (output !== undefined) writeFileSync(output, `${json}\n`)
    else console.log(json)
    return
  }
  validate(result, action === 'crates', values['dry-run'])
}

function runPackages(packages, task) {
  const failed = []
  for (const pkg of packages) {
    console.log(`::group::${task} ${pkg}`)
    try {
      make(task, pkg)
    } catch {
      failed.push(pkg)
    } finally {
      console.log('::endgroup::')
    }
  }
  if (failed.length) throw new Error(`${task} failed: ${failed.join(', ')}`)
}

function validate(result, cratesOnly, dryRun) {
  function run(...task) {
    console.log(`cargo make ${task.join(' ')}`)
    if (!dryRun) make(...task)
  }
  if (!result.format) return console.log('No Rust changes')
  console.log(`Host: ${result.host}; other platforms require CI`)
  if (!cratesOnly) run(result.formatTask)
  if (result.boundaries) run('crate-boundaries')
  for (const pkg of result.crates) {
    if (result.unavailable.includes(pkg))
      console.log(`${pkg} requires Linux; not run`)
    else run('crate-validate', pkg)
  }
  if (!cratesOnly && result.localDesktop !== 'none')
    run(`desktop-${result.localDesktop}`)
  if (!cratesOnly && result.gpui) {
    if (result.host === 'win32') run('gpui-validate')
    else console.log('Clash Verge GPUI requires Windows; not run')
  }
}

try {
  await main(process.argv[2], process.argv.slice(3))
} catch (error) {
  console.error(error.message)
  process.exitCode = 1
}

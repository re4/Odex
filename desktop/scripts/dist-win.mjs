// Tauri signs both the packaged application and NSIS installer when a publisher is configured.
import { spawnSync } from 'node:child_process'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { fileURLToPath, URL } from 'node:url'
import process from 'node:process'
import console from 'node:console'

const cwd = fileURLToPath(new URL('..', import.meta.url))
const { version } = JSON.parse(readFileSync(resolve(cwd, 'package.json'), 'utf8'))
const thumbprint = (process.env.ODEX_WINDOWS_CERT_THUMBPRINT ?? '').replace(/\s/g, '').toUpperCase()
const timestampUrl = process.env.ODEX_WINDOWS_TIMESTAMP_URL
const args = ['node_modules/@tauri-apps/cli/tauri.js', 'build', '--bundles', 'nsis']
if (thumbprint || timestampUrl || process.env.ODEX_REQUIRE_SIGNING === '1') {
  if (!/^[0-9A-F]{40}$/.test(thumbprint)) throw new Error('Set ODEX_WINDOWS_CERT_THUMBPRINT to the signing certificate thumbprint')
  if (!timestampUrl || !/^https?:$/.test(new URL(timestampUrl).protocol)) throw new Error('Set ODEX_WINDOWS_TIMESTAMP_URL to the CA timestamp endpoint')
  const windows = { certificateThumbprint: thumbprint, digestAlgorithm: 'sha256', timestampUrl, tsp: true }
  args.push('--config', JSON.stringify({ bundle: { windows } }))
} else {
  console.warn('Building an unsigned local installer. Set ODEX_REQUIRE_SIGNING=1 for a publisher release.')
}

function run(command, argv, env = process.env) {
  const result = spawnSync(command, argv, { cwd, stdio: 'inherit', env, windowsHide: true })
  if (result.error) throw result.error
  if (result.status !== 0) process.exit(result.status ?? 1)
}

run(process.execPath, [...args, ...process.argv.slice(2)])
if (thumbprint) {
  const folder = resolve(cwd, process.env.CARGO_TARGET_DIR || '../engine/target', 'release')
  const installer = 'Odex_' + version + '_' + process.arch + '-setup.exe'
  for (const path of [resolve(folder, 'odex.exe'), resolve(folder, 'bundle/nsis', installer)]) {
    run('powershell.exe', ['-NoProfile', '-NonInteractive', '-Command', [
      "$ErrorActionPreference = 'Stop'",
      '$signature = Get-AuthenticodeSignature -LiteralPath $env:ODEX_VERIFY_FILE',
      "if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Thumbprint -ne $env:ODEX_VERIFY_CERT -or !$signature.TimeStamperCertificate) { throw ('Untrusted, untimestamped or unexpected signature on ' + $env:ODEX_VERIFY_FILE) }",
      "Write-Output ('Verified publisher and timestamp on ' + $env:ODEX_VERIFY_FILE)"
    ].join('; ')], { ...process.env, ODEX_VERIFY_FILE: path, ODEX_VERIFY_CERT: thumbprint })
  }
}

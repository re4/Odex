// Only the Windows build downloads assets. No model manager, server, SDK or network is needed at runtime.
import { execFileSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { copyFileSync, cpSync, createReadStream, existsSync, mkdirSync, readdirSync, renameSync } from 'node:fs'
import { join } from 'node:path'
import { fileURLToPath, URL } from 'node:url'
import process from 'node:process'
import console from 'node:console'

const cache = fileURLToPath(new URL('../out/nemo/', import.meta.url))
const speech = fileURLToPath(new URL('../src-tauri/windows/nemotron/', import.meta.url))
const system = join(process.env.SystemRoot, 'System32')
const run = (file, args, opts) => execFileSync(file, args, { cwd: cache, windowsHide: true, stdio: 'inherit', ...opts })
mkdirSync(cache, { recursive: true })
mkdirSync(speech, { recursive: true })

async function verified(file, sha256) {
  if (!existsSync(file)) return false
  const hash = createHash('sha256')
  for await (const chunk of createReadStream(file)) hash.update(chunk)
  return hash.digest('hex') === sha256
}

async function asset(name, url, sha256) {
  const dest = join(cache, name)
  if (await verified(dest, sha256)) return dest
  const temp = dest + '.part'
  console.log('Fetching ' + name)
  run(join(system, 'curl.exe'), [
    '--fail', '--silent', '--show-error', '--location', '--retry', '2', '--proto', '=https',
    '--connect-timeout', '30', '--max-time', '600', '--output', temp, url,
  ])
  if (!(await verified(temp, sha256))) throw new Error('SHA-256 mismatch for ' + name)
  renameSync(temp, dest)
  return dest
}

const model = 'nemotron-3.5-asr-streaming-0.6b.q8_0.gguf'
const hash = '3fc991d3badad7277c11030a7519832cddaf2057aafed6d4b25147e953a070b1'
if (!(await verified(join(speech, model), hash))) {
  const src = await asset(model,
    'https://huggingface.co/nvidia/nemotron-3.5-asr-streaming-0.6b/resolve/ea30d66debe3740a08b573244286791d423d6b3e/' + model, hash)
  copyFileSync(src, join(speech, model))
}

// The Vulkan DLLs link to vulkan-1.dll. Keep a separate CPU runtime so machines
// without the loader can start the same helper using the same weights.
const runtimes = {
  vulkan: '3427c6c73003fbb68faa6ff1c0a71adabf22a1814688da6bde05ed8a144a91ea',
  cpu: '18b422adc6866fcc0778c6505a5ea0bd5d4e10e4916cde6b8687b63ac25ae3c8',
}
for (const [backend, checksum] of Object.entries(runtimes)) {
  const folder = 'nemo-speech-0.3.1-windows-x86_64-' + backend
  const archive = await asset(folder + '.zip',
    'https://github.com/NVIDIA/NeMo-Speech.cpp/releases/download/v0.3.1/' + folder + '.zip', checksum)
  run(join(system, 'tar.exe'), ['-xf', archive])
  const bin = join(cache, folder, 'bin')
  const dest = join(speech, backend)
  mkdirSync(dest, { recursive: true })
  for (const file of readdirSync(bin)) {
    if (!file.endsWith('.dll') || /^nemo_speech_(nmt|tts)/.test(file)) continue
    copyFileSync(join(bin, file), join(dest, file))
  }
  if (backend === 'cpu') {
    cpSync(join(cache, folder, 'share/licenses/nemo-speech'), join(speech, 'licenses'), { recursive: true })
  }
}

// Compile against NVIDIA's stable C API with the same MSVC tools required by Tauri.
const vswhere = join(process.env['ProgramFiles(x86)'], 'Microsoft Visual Studio/Installer/vswhere.exe')
const vs = execFileSync(vswhere, [
  '-latest', '-products', '*', '-requires', 'Microsoft.VisualStudio.Component.VC.Tools.x86.x64',
  '-property', 'installationPath', '-utf8',
], { windowsHide: true, encoding: 'utf8' }).trim()
if (!vs) throw new Error('Install the Visual Studio x64 C++ build tools to build Odex speech.')
const sdk = 'nemo-speech-0.3.1-windows-x86_64-cpu'
run(join(system, 'cmd.exe'), ['/d', '/c',
  'call "%ODEX_VCVARS%" >nul && cl.exe /nologo /std:c++17 /O2 /EHsc /W4 /MD /I' + sdk +
  '\\include ..\\..\\scripts\\speech-worker.cpp ' + sdk + '\\lib\\nemo_speech_asr_c.lib /Fe:odex-speech.exe',
], {
  windowsVerbatimArguments: true,
  env: { ...process.env, ODEX_VCVARS: join(vs, 'VC/Auxiliary/Build/vcvars64.bat') },
})
for (const backend of Object.keys(runtimes)) {
  copyFileSync(join(cache, 'odex-speech.exe'), join(speech, backend, 'odex-speech.exe'))
}

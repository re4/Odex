import { chromium, type Browser, type Page } from '@playwright/test'
import { spawn, execFileSync, type ChildProcess } from 'node:child_process'
import fs from 'node:fs'
import net from 'node:net'
import os from 'node:os'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const here = path.dirname(fileURLToPath(import.meta.url))
export const desktopDir = path.resolve(here, '..')
export const repoDir = path.resolve(desktopDir, '..')
const exe = process.platform === 'win32' ? '.exe' : ''

function binary(name: string): string {
  for (const profile of ['debug', 'release']) {
    const p = path.join(repoDir, 'engine', 'target', profile, `${name}${exe}`)
    if (fs.existsSync(p)) return p
  }
  throw new Error(`${name} not built: run \`cargo build -p odex-mock-vllm\` in engine/`)
}

/** The desktop app binary: `ODEX_APP_BIN`, else the debug or release build (`npm run build:debug` / `npm run build`). */
function appBinary(): string {
  if (process.env.ODEX_APP_BIN) return process.env.ODEX_APP_BIN
  for (const profile of ['debug', 'release']) {
    const p = path.join(repoDir, 'engine', 'target', profile, `odex${exe}`)
    if (fs.existsSync(p)) return p
  }
  throw new Error('the app is not built: run `npm run build:debug` in desktop/')
}

export interface MockRule {
  when?: Record<string, unknown>
  reply: Record<string, unknown>
  times?: number
}

export interface Mock {
  url: string
  /** Mock ComfyUI root, when started with `{ comfy: true }`. */
  comfyUrl?: string
  proc: ChildProcess
  requests(): Promise<any[]>
  stop(): void
}

/** Start `odex-mock-vllm` on a free port with a rule policy (plus a mock ComfyUI with `comfy`). */
export async function startMock(rules: MockRule[], opts: { maxModelLen?: number; models?: string[]; apiKey?: string; comfy?: boolean; comfyApiKey?: string; comfyNoSaved?: boolean } = {}): Promise<Mock> {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'odex-mock-'))
  const rulesPath = path.join(dir, 'rules.json')
  fs.writeFileSync(rulesPath, JSON.stringify({ rules }))
  const args = ['--port', '0', '--rules', rulesPath, '--max-model-len', String(opts.maxModelLen ?? 32768), '--delay-ms', '1']
  for (const m of opts.models ?? ['mock-coder']) args.push('--model', m)
  if (opts.apiKey) args.push('--api-key', opts.apiKey)
  if (opts.comfy) args.push('--comfy-port', '0')
  if (opts.comfyApiKey) args.push('--comfy-api-key', opts.comfyApiKey)
  if (opts.comfyNoSaved) args.push('--comfy-no-saved')
  const proc = spawn(binary('odex-mock-vllm'), args, { stdio: ['ignore', 'pipe', 'pipe'] })
  const [url, comfyUrl] = await new Promise<[string, string | undefined]>((resolve, reject) => {
    let buf = ''
    const t = setTimeout(() => reject(new Error(`mock did not start: ${buf}`)), 15_000)
    proc.stdout!.on('data', (d) => {
      buf += String(d)
      const m = /vllm listening on (\S+)/.exec(buf)
      const c = /comfyui listening on (\S+)/.exec(buf)
      if (m && (c || !opts.comfy)) {
        clearTimeout(t)
        resolve([m[1].replace(/\/$/, '').replace(/\/v1$/, ''), c?.[1]])
      }
    })
    proc.on('exit', (c) => reject(new Error(`mock exited ${c}: ${buf}`)))
  })
  return {
    url,
    comfyUrl,
    proc,
    requests: async () => (await (await fetch(`${url}/__mock/requests`)).json()) as any[],
    stop: () => proc.kill(),
  }
}

/** The running app. Its windows are pages of the OS webview's browser, reached over the DevTools protocol. */
export interface App {
  process: ChildProcess
  browser: Browser
  /** The app's open windows. */
  windows(): Page[]
  /** Resolves with the next window the app opens. */
  waitForEvent(event: 'window'): Promise<Page>
}

export interface Launched {
  app: App
  page: Page
  home: string
  project: string
  /** Quit the app. `keep` leaves its home and profile on disk, to start it again with `launch({ reuse })`. */
  close(opts?: { keep?: boolean }): Promise<void>
}

function freePort(): Promise<number> {
  return new Promise((resolve, reject) => {
    const srv = net.createServer()
    srv.once('error', reject)
    srv.listen(0, '127.0.0.1', () => {
      const { port } = srv.address() as net.AddressInfo
      srv.close(() => resolve(port))
    })
  })
}

const isAppUrl = (url: string) => /^(https?:\/\/tauri\.localhost|tauri:\/\/localhost)/.test(url)
const isAppWindow = (p: Page) => isAppUrl(p.url())

/**
 * Call a test hook in the host (`e2e:*` in src-tauri/src/ipc.rs): scripted dialog answers
 * (`setDialog`), what would have gone to the OS (`recorded`), the tray, the window list, the
 * clipboard, and the in-app browser's tabs (`browserViews`, `browserEval`, `browserCdp`, `browserKey`).
 */
export function host<T = any>(page: Page, cmd: string, ...args: unknown[]): Promise<T> {
  return page.evaluate(([c, a]) => (window as any).__odexE2E(c, ...(a as unknown[])), [cmd, args] as const) as Promise<T>
}

/** Close an app window the way the user would (its own close button). */
export async function closeWindow(page: Page): Promise<void> {
  const closed = page.waitForEvent('close', { timeout: 10_000 }).catch(() => {})
  await page.evaluate(() => void (window as any).odex.win.close()).catch(() => {})
  await closed
}

/**
 * Launch the built app with an isolated ~/.odex and profile. `reuse` starts it again on the home
 * and profile of an app closed with `close({ keep: true })`: the user restarting Odex. `config` is
 * a whole config.toml to start on, for a state the app has to cope with rather than produce.
 */
export async function launch(
  opts: { mockUrl?: string; config?: string; onboarded?: boolean; theme?: 'light' | 'dark'; git?: boolean; settings?: Record<string, unknown>; env?: Record<string, string>; reuse?: Launched } = {},
): Promise<Launched> {
  const root = opts.reuse ? path.dirname(opts.reuse.home) : fs.mkdtempSync(path.join(os.tmpdir(), 'odex-e2e-'))
  const home = path.join(root, 'home')
  const project = path.join(root, 'project')
  if (!opts.reuse) {
    fs.mkdirSync(home, { recursive: true })
    fs.mkdirSync(project, { recursive: true })
    fs.writeFileSync(path.join(project, 'README.md'), '# Demo project\n\nA tiny project for Odex tests.\n')
    fs.writeFileSync(path.join(project, 'main.py'), 'def add(a, b):\n    return a + b\n\nprint(add(2, 3))\n')
    if (opts.git !== false) {
      try {
        execFileSync('git', ['init', '-q', '-b', 'main'], { cwd: project })
        execFileSync('git', ['-c', 'user.email=e2e@odex.test', '-c', 'user.name=e2e', 'add', '.'], { cwd: project })
        execFileSync('git', ['-c', 'user.email=e2e@odex.test', '-c', 'user.name=e2e', 'commit', '-q', '-m', 'init'], { cwd: project })
      } catch {
        /* git missing: tests that need it will fail loudly */
      }
    }
    if (opts.config != null) fs.writeFileSync(path.join(home, 'config.toml'), opts.config)
    else if (opts.mockUrl) {
      fs.writeFileSync(
        path.join(home, 'config.toml'),
        [
          'permission_mode = "auto"',
          '',
          '[model_providers.mock]',
          'name = "Mock vLLM"',
          `base_url = "${opts.mockUrl}/v1"`,
          '',
          '[roles]',
          'main = "mock:mock-coder"',
          '',
          '[features]',
          'follow_up_suggestions = false',
          '',
        ].join('\n'),
      )
    }
    fs.writeFileSync(
      path.join(home, 'desktop.json'),
      JSON.stringify({ onboarded: opts.onboarded ?? true, theme: opts.theme ?? 'light', notifyTurnComplete: 'never', notifyApprovals: false, keepAwake: false, keepRunningInTray: false, reducedMotion: 'on', ...opts.settings }),
    )
    // the window opens at the size the tests (and the visual baselines) are written for
    fs.writeFileSync(path.join(home, 'window-state.json'), JSON.stringify({ width: 1280, height: 820 }))
  }
  const port = await freePort()
  const proc = spawn(appBinary(), [], {
    env: {
      ...process.env,
      ODEX_HOME: home,
      ODEX_USER_DATA: path.join(root, 'userdata'),
      ODEX_E2E: '1',
      ODEX_LOG: 'warn',
      // The UI runs in the OS webview: Playwright drives it over the DevTools protocol. A test window
      // is often behind other windows; it must keep rendering there (synthetic input waits for frames).
      ODEX_WEBVIEW_ARGS: `--remote-debugging-port=${port} --disable-features=CalculateNativeWinOcclusion --disable-backgrounding-occluded-windows --disable-renderer-backgrounding`,
      ...opts.env,
    } as Record<string, string>,
    stdio: ['ignore', 'ignore', 'pipe'],
  })
  let stderr = ''
  proc.stderr!.on('data', (d) => (stderr = (stderr + String(d)).slice(-4000)))
  let exited: number | null | undefined
  proc.once('exit', (c) => (exited = c))
  const kill = () => {
    try {
      proc.kill()
    } catch {
      /* already gone */
    }
  }
  let browser: Browser | undefined
  const deadline = Date.now() + 45_000
  while (!browser && Date.now() < deadline) {
    if (exited !== undefined) throw new Error(`the app exited (${exited}) before its window opened: ${stderr}`)
    browser = await chromium.connectOverCDP(`http://127.0.0.1:${port}`).catch(() => undefined)
    if (!browser) await new Promise((r) => setTimeout(r, 200))
  }
  if (!browser) {
    kill()
    throw new Error(`could not attach to the app's webview on port ${port}: ${stderr}`)
  }
  const attachedBrowser = browser
  const context = attachedBrowser.contexts()[0]
  let page = context.pages().find(isAppWindow)
  while (!page && Date.now() < deadline) {
    await new Promise((r) => setTimeout(r, 100))
    page = context.pages().find(isAppWindow)
  }
  if (!page) {
    kill()
    throw new Error('the app opened no window')
  }
  const main = page
  await main.waitForFunction(() => (window as any).odex !== undefined)
  const app: App = {
    process: proc,
    browser: attachedBrowser,
    windows: () => context.pages().filter(isAppWindow),
    waitForEvent: async () => {
      // a new webview starts at about:blank: hand it over once it is showing the app
      const opened = await context.waitForEvent('page')
      await opened.waitForURL((u) => isAppUrl(u.href), { timeout: 30_000 })
      return opened
    },
  }
  return {
    app,
    page: main,
    home,
    project,
    close: async ({ keep = false } = {}) => {
      const gone = new Promise<void>((r) => (exited !== undefined ? r() : proc.once('exit', () => r())))
      // quit like the user would, so the engine stops cleanly; kill only if that hangs
      await main.evaluate(() => void (window as any).odex.app.quit()).catch(() => {})
      await Promise.race([gone, new Promise((r) => setTimeout(r, 8000))])
      if (exited === undefined) kill()
      await attachedBrowser.close().catch(() => {})
      if (keep) return
      try {
        fs.rmSync(root, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 })
      } catch {
        /* the webview may still hold its profile briefly on Windows */
      }
    },
  }
}

/** Wait until the engine reports ready. */
export async function engineReady(page: Page): Promise<void> {
  await page.waitForFunction(async () => (await (window as any).odex.engineInfo()).state === 'ready', null, { timeout: 30_000 })
}

/** Register the test project through the engine (no native folder dialog). */
export async function addProject(page: Page, folder: string): Promise<string> {
  return page.evaluate(async (f) => {
    const w = window as any
    await w.odex.request('trust/set', { path: f, trusted: true })
    const r = await w.odex.request('project/add', { folders: [f], create: false })
    return r.project.id as string
  }, folder)
}

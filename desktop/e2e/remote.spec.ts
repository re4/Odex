import { test, expect, type Page } from '@playwright/test'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import { closeWindow, engineReady, launch, repoDir, startMock, type Launched, type Mock } from './harness'

/**
 * Remote windows: a window whose engine runs on another machine over ssh.
 *
 * `ssh` is replaced by `odex-fake-ssh` (engine/mock-vllm), which runs the remote command on this
 * machine with a home of its own, so the "remote" engine is a second, separate `odex-engine`.
 * Build both first: `cargo build -p odex-mock-vllm -p odex-engine` in engine/.
 */

const exe = process.platform === 'win32' ? '.exe' : ''
const bin = (name: string) => {
  for (const profile of ['debug', 'release']) {
    const p = path.join(repoDir, 'engine', 'target', profile, `${name}${exe}`)
    if (fs.existsSync(p)) return p
  }
  throw new Error(`${name} is not built: run \`cargo build -p odex-mock-vllm -p odex-engine\` in engine/`)
}

let mock: Mock
let L: Launched
let remoteRoot: string
let remoteHome: string
let remoteProject: string
let sshLog: string
let remote: Page

async function rpc<T = any>(page: Page, method: string, params: unknown): Promise<T> {
  return page.evaluate(([m, p]) => (window as any).odex.request(m, p), [method, params] as const) as Promise<T>
}

function sshCalls(): any[] {
  const file = path.join(sshLog, 'calls.jsonl')
  if (!fs.existsSync(file)) return []
  return fs
    .readFileSync(file, 'utf8')
    .split('\n')
    .filter(Boolean)
    .map((l) => JSON.parse(l))
}

function alive(pid: number): boolean {
  try {
    process.kill(pid, 0)
    return true
  } catch {
    return false
  }
}

/** Answer the app's one-line prompt dialog. */
async function answer(page: Page, title: string | RegExp, text: string): Promise<void> {
  const dlg = page.getByRole('dialog', { name: title })
  await dlg.locator('input').fill(text)
  await dlg.locator('input').press('Enter')
  await expect(dlg).toHaveCount(0)
}

test.beforeAll(async () => {
  mock = await startMock([
    {
      when: { last_role: 'user', last_user_contains: 'write the remote file' },
      reply: { kind: 'tool_calls', calls: [{ name: 'write_file', arguments: { path: 'made-remotely.txt', content: 'written by the remote engine\n' } }] },
    },
    { when: { last_role: 'tool', last_user_contains: 'write the remote file' }, reply: { kind: 'text', text: 'The remote file is written.' } },
    {
      when: { last_role: 'user', last_user_contains: 'install remote deps' },
      reply: { kind: 'tool_calls', calls: [{ name: 'shell', arguments: { command: 'echo remote-install', escalated: true, justification: 'needs network' } }] },
    },
    { when: { last_role: 'tool', last_user_contains: 'install remote deps' }, reply: { kind: 'text', text: 'Remote install finished.' } },
    { when: { structured: true }, reply: { kind: 'text', text: '{"title":"Remote work"}' } },
    { when: {}, reply: { kind: 'text', text: 'Hello from wherever I run.' } },
  ])
  // the remote machine: its own Odex home (pointing at the same model server) and a project folder
  remoteRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'odex-remote-'))
  remoteHome = path.join(remoteRoot, 'home')
  remoteProject = path.join(remoteRoot, 'srv', 'app')
  sshLog = path.join(remoteRoot, 'ssh')
  for (const d of [remoteHome, remoteProject, sshLog]) fs.mkdirSync(d, { recursive: true })
  fs.writeFileSync(path.join(remoteProject, 'README.md'), '# Remote app\n')
  fs.writeFileSync(
    path.join(remoteHome, 'config.toml'),
    ['permission_mode = "auto"', '', '[model_providers.mock]', 'name = "Mock vLLM"', `base_url = "${mock.url}/v1"`, '', '[roles]', 'main = "mock:mock-coder"', '', '[features]', 'follow_up_suggestions = false', ''].join('\n'),
  )
  L = await launch({
    mockUrl: mock.url,
    env: {
      ODEX_SSH: bin('odex-fake-ssh'),
      ODEX_FAKE_SSH_HOME: remoteHome,
      ODEX_FAKE_SSH_DIR: sshLog,
      // "the remote machine has odex-engine on its PATH"
      PATH: `${path.dirname(bin('odex-engine'))}${path.delimiter}${process.env.PATH ?? ''}`,
    },
  })
  await engineReady(L.page)
})

test.afterAll(async () => {
  await L?.close()
  mock?.stop()
  try {
    fs.rmSync(remoteRoot, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 })
  } catch {
    /* a just-stopped engine may still hold its home briefly on Windows */
  }
})

test('a remote window talks to the engine on the other machine', async () => {
  const { page, app } = L
  // a host that ssh could read as an option is refused before anything runs
  await expect(page.evaluate(() => (window as any).odex.win.openRemote('-oProxyCommand=calc'))).rejects.toThrow(/cannot start with/)
  await expect(page.evaluate(() => (window as any).odex.win.openRemote('box; rm -rf ~'))).rejects.toThrow(/not a valid SSH host/)
  expect(sshCalls()).toHaveLength(0)

  // open it from the command palette
  await page.keyboard.press('Control+K')
  const palette = page.getByRole('dialog', { name: 'Command palette' })
  await palette.getByRole('textbox').fill('Open remote host')
  const opened = app.waitForEvent('window')
  await palette.getByText('Open remote host (SSH)…').click()
  await answer(page, /^SSH host/, 'me@devbox')
  remote = await opened
  await remote.waitForFunction(() => (window as any).odex !== undefined)
  await engineReady(remote)

  // ssh was called the way a real client needs: no prompts, options ended, the engine as the command
  const call = sshCalls().at(-1)
  expect(call.args).toEqual(['-T', '-o', 'BatchMode=yes', '-o', 'ServerAliveInterval=30', '--', 'me@devbox', 'odex-engine app-server'])
  expect(call.host).toBe('me@devbox')

  // the window says where it works, and its engine is not the local one
  await expect(remote.locator('[data-remote-host="me@devbox"]')).toHaveText('SSH: me@devbox')
  const info = await remote.evaluate(() => (window as any).odex.engineInfo())
  expect(info.remote).toEqual({ host: 'me@devbox', command: 'odex-engine app-server' })
  expect(info.init?.odexHome ?? info.init?.home ?? JSON.stringify(info.init)).toContain(path.basename(remoteRoot))
  const localInfo = await page.evaluate(() => (window as any).odex.engineInfo())
  expect(localInfo.remote ?? null).toBeNull()
  // the host is remembered for next time
  await expect.poll(async () => (await page.evaluate(() => (window as any).odex.settings.get())).remoteHosts).toEqual([{ host: 'me@devbox' }])

  // a key typed in this window is neither stored on this machine nor sent to the other one
  await expect(remote.evaluate(() => (window as any).odex.secrets.set('provider:mock:api_key', 'sk-not-for-here'))).rejects.toThrow(/are set on that machine/)
  expect(await page.evaluate(() => (window as any).odex.secrets.has('provider:mock:api_key'))).toBe(false)

  // adding a project asks for a path on that machine (there is nothing to browse from here)
  await rpc(remote, 'trust/set', { path: remoteProject, trusted: true })
  await remote.getByRole('navigation', { name: 'Threads' }).getByRole('button', { name: 'Add a project folder' }).click()
  await answer(remote, /^Project folder on me@devbox/, remoteProject)
  await expect(remote.locator('.sidebar-section[data-project="app"]')).toBeVisible()
  const remoteProjects = (await rpc(remote, 'project/list', {})).projects
  expect(remoteProjects.map((p: any) => p.name)).toEqual(['app'])
  expect((await rpc(page, 'project/list', {})).projects.map((p: any) => p.name)).not.toContain('app')

  // a turn runs there: the tool call writes into the remote project
  const started = await rpc(remote, 'thread/start', { projectId: remoteProjects[0].id, name: 'Remote thread', permissionMode: 'auto' })
  await remote.locator('.thread-row', { hasText: 'Remote thread' }).click()
  const box = remote.getByRole('textbox', { name: 'Message' })
  await box.fill('write the remote file')
  await box.press('Enter')
  await expect(remote.getByText('The remote file is written.')).toBeVisible()
  expect(fs.readFileSync(path.join(remoteProject, 'made-remotely.txt'), 'utf8')).toBe('written by the remote engine\n')
  expect(fs.existsSync(path.join(L.project, 'made-remotely.txt'))).toBe(false)

  // what the remote engine asks goes to this window only, and the answer goes back
  await box.fill('install remote deps')
  await box.press('Enter')
  const card = remote.getByRole('alertdialog')
  await expect(card).toBeVisible()
  await expect(card.getByText('echo remote-install')).toBeVisible()
  await expect(page.getByRole('alertdialog')).toHaveCount(0)
  expect(await page.evaluate(() => (window as any).__odexStore.getState().serverRequests?.length ?? 0)).toBe(0)
  await card.getByRole('button', { name: 'Approve', exact: true }).click()
  await expect(remote.getByText('Remote install finished.')).toBeVisible()

  // the local window never saw the remote thread, and the remote one sees none of the local ones
  const local = await rpc(page, 'thread/start', { name: 'Local thread', permissionMode: 'auto' })
  const localIds = (await rpc(page, 'thread/list', { limit: 100 })).threads.map((t: any) => t.id)
  const remoteIds = (await rpc(remote, 'thread/list', { limit: 100 })).threads.map((t: any) => t.id)
  expect(localIds).toContain(local.thread.id)
  expect(localIds).not.toContain(started.thread.id)
  expect(remoteIds).toContain(started.thread.id)
  expect(remoteIds).not.toContain(local.thread.id)
  await expect(remote.locator('.thread-row', { hasText: 'Local thread' })).toHaveCount(0)
  await expect(page.locator('.thread-row', { hasText: 'Remote thread' })).toHaveCount(0)
})

test('closing the window ends the connection', async () => {
  const call = sshCalls().at(-1)
  expect(alive(call.pid)).toBe(true)
  await closeWindow(remote)
  await expect.poll(() => alive(call.pid), { timeout: 15_000 }).toBe(false)
  // the engine at the other end stops when its connection goes away
  await expect.poll(() => alive(call.childPid), { timeout: 15_000 }).toBe(false)
  // the local engine is untouched
  expect((await L.page.evaluate(() => (window as any).odex.engineInfo())).state).toBe('ready')
})

test('a refused connection says why and can be retried', async () => {
  const { page, app } = L
  const opened = app.waitForEvent('window')
  await page.evaluate(() => (window as any).odex.win.openRemote('denied@devbox'))
  const win = await opened
  await win.waitForFunction(() => (window as any).odex !== undefined)
  const banner = win.getByRole('alert')
  await expect(banner).toContainText('Not connected to denied@devbox')
  await expect(banner).toContainText('Permission denied (publickey)')
  await expect(banner).toContainText('without asking for a password')
  await expect(rpc(win, 'project/list', {})).rejects.toThrow(/not connected to denied@devbox/)
  // Reconnect tries again
  const before = sshCalls().filter((c) => c.host === 'denied@devbox').length
  await banner.getByRole('button', { name: 'Reconnect' }).click()
  await expect.poll(() => sshCalls().filter((c) => c.host === 'denied@devbox').length).toBe(before + 1)
  await expect(banner).toContainText('Permission denied')
  await closeWindow(win)
})

test('a missing engine on the remote machine is explained', async () => {
  const { page, app } = L
  const opened = app.waitForEvent('window')
  await page.evaluate(() => (window as any).odex.win.openRemote('other@devbox', 'no-such-odex-engine app-server'))
  const win = await opened
  await win.waitForFunction(() => (window as any).odex !== undefined)
  const banner = win.getByRole('alert')
  await expect(banner).toContainText('was not found on other@devbox')
  await closeWindow(win)
})

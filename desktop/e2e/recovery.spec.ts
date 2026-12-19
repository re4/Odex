import { expect, test } from '@playwright/test'
import { execFileSync } from 'node:child_process'
import fs from 'node:fs'
import path from 'node:path'
import { addProject, engineReady, launch, startMock, type Launched, type Mock } from './harness'

let host: Launched
let mock: Mock
const chip = (name: string) => host.page.locator('[data-chip="' + name + '"]')
const button = (name: string) => host.page.getByRole('button', { name, exact: true })
const box = () => host.page.getByRole('textbox', { name: 'Message' })
const rpc = (method: string, args: unknown = {}) =>
  host.page.evaluate(([m, a]) => (window as any).odex.request(m, a), [method, args] as const)
const state = () => host.page.evaluate(() => {
  const s = (window as any).__odexStore.getState()
  return { count: s.threadOrder.length, view: s.ui.view, thread: s.threads[s.selectedThreadId]?.thread }
})
async function pick(key: string, name: RegExp) {
  await chip(key).click()
  await host.page.getByRole('menuitem', { name }).click()
}
async function send(text: string) {
  await box().fill(text)
  if (text.startsWith('/')) await box().press('Escape')
  await box().press('Enter')
}
async function project() {
  await addProject(host.page, host.project)
  await pick('project', /^project/)
}
test.beforeEach(async () => {
  mock = await startMock([
    { when: { structured: true }, reply: { kind: 'text', text: '{"title":"Fixture"}' } },
    { when: {}, reply: { kind: 'text', text: 'Sample response.' } },
  ], { models: ['mock-coder', 'muse-glimmer', 'Qwen4-35B'] })
  host = await launch({ mockUrl: mock.url })
  await engineReady(host.page)
  await expect(chip('model')).toHaveText('mock-coder')
})
test.afterEach(async () => {
  await host?.close()
  mock?.stop()
})

test('Home survives Settings and Activity, and a bad goal keeps its draft', async () => {
  await pick('model', /muse-glimmer/)
  await box().fill('Keep this draft')
  await button('Settings').click()
  await button('Back to app').click()
  await expect(box()).toHaveValue('Keep this draft')
  await expect(chip('model')).toHaveText('muse-glimmer')
  await host.page.keyboard.press('Control+Alt+u')
  await expect(box()).toBeHidden()
  await host.page.keyboard.press('Control+Alt+u')
  await expect(box()).toHaveValue('Keep this draft')
  await send('/goal --time bad')
  await expect(box()).toHaveValue('/goal --time bad')
  expect((await rpc('thread/list', {})).threads).toHaveLength(0)
})

test('Muse Low does not turn off thinking on Qwen4', async () => {
  await pick('model', /muse-glimmer/)
  await pick('effort', /Low/)
  await pick('model', /Qwen4/)
  await expect(chip('effort')).not.toHaveText('No thinking')
  await send('First model change')
  await expect(host.page.getByText('Sample response.').first()).toBeVisible()
  const body = (await mock.requests()).find(r => r.body.tools?.length && r.body.model === 'Qwen4-35B')?.body
  expect(body).toBeTruthy()
  expect(body.reasoning_effort).not.toBe('none')
  expect(body.chat_template_kwargs?.enable_thinking).not.toBe(false)
})

test('the first Home message includes the active IDE selection', async () => {
  await project()
  const dir = path.join(host.home, 'ide')
  fs.mkdirSync(dir, { recursive: true })
  fs.writeFileSync(path.join(dir, 'example.json'), JSON.stringify({
    editor: 'vscode', workspaceFolders: [host.project], activeFile: path.join(host.project, 'main.py'),
    selection: { startLine: 1, endLine: 2, text: 'def add(a, b):\n    return a + b' }, openFiles: [], updatedAt: Date.now(),
  }))
  await host.page.evaluate(() => window.dispatchEvent(new Event('focus')))
  await send('/ide-context on')
  await expect(chip('ide')).toHaveAttribute('aria-pressed', 'true')
  await send('Question about my selection')
  await expect(host.page.getByText('Sample response.').first()).toBeVisible()
  const body = (await mock.requests()).find(r => r.body.tools?.length && JSON.stringify(r.body.messages).includes('Question about my selection'))?.body
  expect(JSON.stringify(body.messages)).toContain('<ide_context>')
  expect((await state()).thread.ideContext).toBe(true)
})

for (const command of ['/goal --tokens 50 Describe the sample file', '/init']) {
  test(command.split(' ')[0] + ' uses the selected worktree, model and thinking level', async () => {
    await project()
    await pick('model', /muse-glimmer/)
    await pick('effort', /Medium/)
    await pick('runMode', /Worktree/)
    await send(command)
    await expect.poll(async () => (await state()).thread?.runMode).toBe('worktree')
    const thread = (await state()).thread
    expect(thread.cwd).toBeTruthy()
    expect(path.resolve(thread.cwd)).not.toEqual(path.resolve(host.project))
    expect(thread.model).toContain('muse-glimmer')
    expect(thread.effort).toBe('medium')
    if (command === '/init') {
      await expect.poll(async () => (await mock.requests()).find(r => r.body.tools?.length)?.body).toMatchObject({
        model: 'muse-glimmer', reasoning_effort: 'medium',
      })
    }
  })
}

test('a missing worktree branch keeps Plan and the draft without creating an empty thread', async () => {
  const git = (...args: string[]) => execFileSync('git', args, { cwd: host.project, stdio: 'pipe' })
  git('branch', 'audit-example')
  await project()
  await pick('runMode', /Worktree/)
  await expect(chip('branch')).toContainText('main')
  await pick('branch', /audit-example/)
  await button('Plan').click()
  git('branch', '-m', 'audit-example', 'audit-renamed')
  await send('Keep my worktree draft')
  await expect(host.page.getByText(/Could not start a thread/).first()).toBeVisible()
  await expect(box()).toHaveValue('Keep my worktree draft')
  await expect(button('Plan')).toHaveAttribute('aria-pressed', 'true')
  expect((await rpc('thread/list', {})).threads).toHaveLength(0)
})

test('preset reload accepts quoted and commented TOML, reports bad regexes, and updates discovered models', async () => {
  await button('Settings').click()
  await host.page.getByRole('navigation', { name: 'Settings sections' }).getByRole('button', { name: 'Models & Endpoints', exact: true }).click()
  await host.page.getByLabel('Test served model name').fill('muse-glimmer')
  const match = host.page.getByRole('status', { name: 'Preset match' })
  await expect(match).toContainText('muse-glimmer-1_5')
  await expect(match).toContainText('Low / Medium / High / Extra high')
  const file = path.join(host.home, 'presets.toml')
  fs.writeFileSync(file, [
    '[presets.commented] # my server', 'display_name = "Commented"', 'match = ["mock-coder"]',
    '[presets."local.model"]', 'display_name = "Dotted"', 'match = ["dotted-model"]',
    '[presets.review]', 'display_name = "Review"', 'match = ["regex:^muse-glimmer$"]',
    '[presets.review.settings]', 'thinking = "enable_thinking"',
    '[presets.typo]', 'display_name = "Typo"', 'match = ["regex:("]', '',
  ].join('\n'))
  await button('Reload presets').click()
  await expect(match).toContainText('review')
  const result = await rpc('preset/preview', { model: 'muse-glimmer' })
  expect(result.preset).toBe('review')
  expect(result.pattern).toContain('regex:')
  expect(result.levels.length).toBeGreaterThan(0)
  expect(result.warnings.join(' ')).toMatch(/typo|regex/)
  expect((await rpc('preset/list')).presets.map((p: any) => p.id)).toEqual(expect.arrayContaining(['commented', 'local.model', 'review']))
  await expect.poll(async () => (await rpc('model/list')).models.find((m: any) => m.modelId === 'muse-glimmer')?.preset).toBe('review')
})

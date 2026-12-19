import { test, expect, type Page } from '@playwright/test'
import fs from 'node:fs'
import path from 'node:path'
import { desktopDir, engineReady, launch, startMock, type Launched, type Mock } from './harness'

// Models & Endpoints: removing and restoring models, and the ComfyUI image /
// 3D generation roles end to end (mock vLLM + mock ComfyUI).

const SHOTS = path.join(desktopDir, 'test-results', process.env.ODEX_OUT || 'out', 'models-shots')

let mock: Mock
let L: Launched

const rpc = (page: Page, method: string, params: unknown = {}) => page.evaluate(([m, p]) => (window as any).odex.request(m, p), [method, params] as const) as Promise<any>
const configText = () => fs.readFileSync(path.join(L.home, 'config.toml'), 'utf8')

async function openPanel(page: Page, label: string): Promise<void> {
  const nav = page.getByRole('navigation', { name: 'Settings sections' })
  await expect(async () => {
    if (!(await nav.isVisible())) {
      await page.locator('body').focus().catch(() => {})
      await page.keyboard.press('Control+,')
    }
    await expect(nav).toBeVisible({ timeout: 2000 })
  }).toPass({ timeout: 20_000 })
  await nav.getByRole('button', { name: label, exact: true }).click()
  await expect(page.getByRole('heading', { name: label, exact: true, level: 2 })).toBeVisible()
}

const TXT2IMG = {
  '6': { class_type: 'CLIPTextEncode', inputs: { text: '{{prompt}}', clip: ['4', 1] } },
  '3': { class_type: 'KSampler', inputs: { seed: 1, model: ['4', 0] } },
  '9': { class_type: 'SaveImage', inputs: { filename_prefix: 'odex', images: ['8', 0] } },
}

test.beforeAll(async () => {
  mock = await startMock(
    [
      { when: { last_role: 'user', last_user_contains: 'draw a lighthouse' }, reply: { kind: 'tool_calls', calls: [{ name: 'generate_image', arguments: { prompt: 'A lighthouse at dusk' } }] } },
      { when: { last_role: 'tool', last_user_contains: 'draw a lighthouse' }, reply: { kind: 'text', text: 'Your lighthouse is ready.' } },
      { when: { last_role: 'user', last_user_contains: 'paint a fox' }, reply: { kind: 'tool_calls', calls: [{ name: 'generate_image', arguments: { prompt: 'A red fox' } }] } },
      { when: { last_role: 'tool', last_user_contains: 'paint a fox' }, reply: { kind: 'text', text: 'Your fox is ready.' } },
      { when: { structured: true }, reply: { kind: 'text', text: '{"title":"Lighthouse"}' } },
      { when: {}, reply: { kind: 'text', text: 'OK' } },
    ],
    { models: ['mock-coder', 'mock-small'], comfy: true },
  )
  L = await launch({ mockUrl: mock.url })
  await engineReady(L.page)
  fs.mkdirSync(SHOTS, { recursive: true })
})

test.afterAll(async () => {
  await L?.close()
  mock?.stop()
})

test('remove a model, then restore it', async () => {
  const { page } = L
  await openPanel(page, 'Models & Endpoints')
  const row = page.locator('tr', { hasText: 'mock:mock-small' })
  await expect(row).toBeVisible()
  await page.getByRole('button', { name: 'Remove mock:mock-small' }).click()
  await page.getByRole('dialog').getByRole('button', { name: 'Remove', exact: true }).click()
  await expect(row).toHaveCount(0)
  await expect.poll(configText).toMatch(/hidden_models = \["mock:mock-small"\]/)
  expect((await rpc(page, 'model/list')).models.map((m: any) => m.key)).toEqual(['mock:mock-coder'])
  await expect(page.getByLabel('Compactor model').locator('option', { hasText: 'mock-small' })).toHaveCount(0)
  await page.screenshot({ path: path.join(SHOTS, 'removed.png'), fullPage: true })

  await page.getByText('Removed models (1)').click()
  await page.getByRole('button', { name: 'Restore mock:mock-small' }).click()
  await expect(page.locator('tr', { hasText: 'mock:mock-small' })).toBeVisible()
  await expect.poll(configText).not.toMatch(/mock-small/)
})

test('thinking modes: choose how a model thinks; the mode reaches the request', async () => {
  const { page } = L
  await openPanel(page, 'Models & Endpoints')
  // a model without a preset and without a Doctor run has nothing to choose
  await expect(page.getByTestId('thinking-mock-coder')).toContainText('No thinking')
  await page.getByTestId('thinking-mock-coder').click()
  const dlg = page.getByRole('dialog', { name: /^Thinking: / })
  await expect(dlg).toBeVisible()
  await dlg.getByLabel('How thinking is switched').selectOption('enable_thinking')
  await expect(dlg.getByTestId('thinking-modes').locator('.badge')).toHaveText(['Off', 'On'])
  await dlg.getByLabel('Mode for new threads').selectOption({ label: 'On' })
  await expect.poll(configText).toMatch(/enable_thinking/)
  await page.screenshot({ path: path.join(SHOTS, 'thinking-editor.png') })
  await dlg.getByRole('button', { name: 'Done' }).click()
  await expect(dlg).toBeHidden()
  await expect(page.getByTestId('thinking-mock-coder')).toContainText('Off / On')
  const model = (await rpc(page, 'model/list')).models.find((m: any) => m.key === 'mock:mock-coder')
  expect(model.thinkingLevels.map((l: any) => l.label)).toEqual(['Off', 'On'])

  // a new thread uses the default mode: the switch is sent with the request
  await page.evaluate(() => (window as any).__odexStore.getState().selectThread(null))
  const box = page.getByRole('textbox', { name: 'Message' })
  await box.fill('think this through please')
  await box.press('Enter')
  const turnRequest = async () => (await mock.requests()).find((r: any) => (r.body?.tools ?? []).length > 0 && JSON.stringify(r.body.messages ?? '').includes('think this through please'))
  await expect.poll(async () => (await turnRequest())?.body?.chat_template_kwargs?.enable_thinking, { timeout: 30_000 }).toBe(true)

  // the levels control sends the effort field instead
  await rpc(page, 'model/setThinking', { key: 'mock:mock-coder', control: 'reasoning_effort' })
  const levels = (await rpc(page, 'model/list')).models.find((m: any) => m.key === 'mock:mock-coder').thinkingLevels.map((l: any) => l.label)
  expect(levels).toEqual(['Off', 'Low', 'Medium', 'High'])
  await rpc(page, 'model/setThinking', { key: 'mock:mock-coder', control: 'none' })
  expect((await rpc(page, 'model/list')).models.find((m: any) => m.key === 'mock:mock-coder').thinkingLevels).toEqual([])
})

test('muse-glimmer offers four thinking strengths and sends the selected one', async () => {
  const m = await startMock([{ when: {}, reply: { kind: 'text', text: 'OK' } }], { models: ['mock-coder', 'muse-glimmer'] })
  const l = await launch({ mockUrl: m.url })
  try {
    const { page } = l
    await engineReady(page)
    const model = page.locator('[data-chip="model"]')
    await expect(model).toHaveText('mock-coder')
    await model.click()
    await page.getByRole('menuitem', { name: /muse-glimmer/ }).click()
    await expect(model).toHaveText('muse-glimmer')
    const effort = page.locator('[data-chip="effort"]')
    await expect(effort).toHaveText('Extra high')
    await effort.click()
    const menu = page.getByRole('menu')
    await expect(menu.getByRole('menuitem')).toHaveText([/Low/, /Medium/, /High/, /Extra high/])
    await page.screenshot({ path: path.join(SHOTS, 'muse-glimmer.png') })
    await menu.getByRole('menuitem', { name: /Medium/ }).click()
    const box = page.getByRole('textbox', { name: 'Message' })
    await box.fill('Check the selected thinking level')
    await box.press('Enter')
    const turnRequest = async () => (await m.requests()).find((r) => r.body?.model === 'muse-glimmer' && r.body.tools?.length)?.body
    await expect.poll(turnRequest).toMatchObject({ reasoning_effort: 'medium', chat_template_kwargs: { reasoning_effort: 'medium' } })
    await expect(effort).toHaveText('Medium')
  } finally {
    await l.close()
    m.stop()
  }
})

test('ComfyUI: connect, pick a workflow, generate an image', async () => {
  const { page } = L
  const dir = path.join(L.home, 'comfyui')
  fs.mkdirSync(dir, { recursive: true })
  fs.writeFileSync(path.join(dir, 'flux.json'), JSON.stringify(TXT2IMG))
  fs.writeFileSync(path.join(dir, 'ui-export.json'), JSON.stringify({ nodes: [], links: [] }))
  await openPanel(page, 'Context')
  await openPanel(page, 'Models & Endpoints')

  const image = page.getByLabel('Image generation workflow')
  await expect(image).toBeDisabled()
  await page.getByLabel('Server URL').fill(mock.comfyUrl!)
  await page.getByLabel('Server URL').press('Enter')
  await expect(page.getByText('Connected · ComfyUI 0.3.60-mock')).toBeVisible()
  await expect.poll(configText).toContain(`url = "${mock.comfyUrl}"`)
  await expect(image).toBeEnabled()
  await expect(page.getByText(/UI-format workflow/)).toBeVisible()
  // imported workflows, ComfyUI's templates the server can run, then the ones saved in ComfyUI itself
  await expect(page.getByTestId('comfy-templates')).toContainText('ready on your ComfyUI')
  await expect(image.locator('option')).toHaveText([
    'Off',
    'flux',
    'Ideogram 4.0 (ComfyUI-Ideogram4 nodes)',
    'Ideogram v4 Int8: Text to Image',
    '1 more need a Comfy.org API key (ComfyUI section below)',
    '3d/image to mesh',
    'txt2img',
  ])
  await image.selectOption('flux')
  await expect.poll(configText).toMatch(/image_workflow = "flux"/)
  await expect(page.locator('.badge', { hasText: 'Image generation' })).toBeVisible()
  await page.getByRole('heading', { name: 'ComfyUI' }).scrollIntoViewIfNeeded()
  await page.screenshot({ path: path.join(SHOTS, 'comfyui.png'), fullPage: true })

  // the agent gets generate_image and the result shows in the thread
  // (a thread in the temp project: chats without one run in the real home folder)
  await page.getByRole('button', { name: 'Back to app' }).click()
  const t = await rpc(page, 'thread/start', { cwd: L.project, name: 'Lighthouse' })
  await page.evaluate((id) => (window as any).__odexStore.getState().selectThread(id), t.thread.id)
  const box = page.getByRole('textbox', { name: 'Message' })
  await expect(box).toBeVisible()
  await box.fill('Please draw a lighthouse')
  await box.press('Enter')
  await expect(page.getByText('Your lighthouse is ready.')).toBeVisible()
  await expect(page.getByText('Generated image generated/a-lighthouse-at-dusk.png')).toBeVisible()
  const reqs = await mock.requests()
  expect(reqs.some((r: any) => (r.body?.tools ?? []).some((t: any) => t.function.name === 'generate_image'))).toBe(true)
  const toolTexts = reqs.flatMap((r: any) => (r.body?.messages ?? []).filter((m: any) => m.role === 'tool').map((m: any) => JSON.stringify(m.content)))
  expect(toolTexts.some((t: string) => t.includes('saved generated/a-lighthouse-at-dusk.png'))).toBe(true)
  expect(fs.readFileSync(path.join(L.project, 'generated', 'a-lighthouse-at-dusk.png')).subarray(0, 4).toString('latin1')).toBe('\x89PNG')
  await page.screenshot({ path: path.join(SHOTS, 'generated.png') })
})

test('ComfyUI: use workflows saved in ComfyUI', async () => {
  const { page } = L
  await openPanel(page, 'Context')
  await openPanel(page, 'Models & Endpoints')
  const image = page.getByLabel('Image generation workflow')
  const model3d = page.getByLabel('3D generation workflow')
  await expect(image.locator('optgroup[label="Saved in ComfyUI"] option')).toHaveText(['3d/image to mesh', 'txt2img'])

  // picking one converts it (UI format → API format), finds its prompt box and assigns it
  await image.selectOption({ label: 'txt2img' })
  await expect(page.getByText('Imported txt2img from ComfyUI')).toBeVisible()
  await expect.poll(configText).toMatch(/image_workflow = "txt2img"/)
  await expect(image).toHaveValue('txt2img')
  await model3d.selectOption({ label: '3d/image to mesh' })
  await expect.poll(configText).toMatch(/model3d_workflow = "image to mesh"/)
  const row = (name: string) => page.locator('.row.small', { has: page.locator('b', { hasText: new RegExp(`^${name}$`) }) })
  await expect(row('txt2img')).toContainText('{{prompt}}')
  await expect(row('image to mesh')).toContainText('{{image}}')
  const saved = JSON.parse(fs.readFileSync(path.join(L.home, 'comfyui', 'txt2img.json'), 'utf8'))
  expect(saved['6'].inputs.text).toBe('{{prompt}}')
  expect(saved['3'].inputs.positive).toEqual(['6', 0])
  await page.getByRole('heading', { name: 'Roles' }).scrollIntoViewIfNeeded()
  await page.screenshot({ path: path.join(SHOTS, 'comfyui-saved.png') })

  // and the agent generates with it
  await page.getByRole('button', { name: 'Back to app' }).click()
  const t = await rpc(page, 'thread/start', { cwd: L.project, name: 'Fox' })
  await page.evaluate((id) => (window as any).__odexStore.getState().selectThread(id), t.thread.id)
  const box = page.getByRole('textbox', { name: 'Message' })
  await box.fill('Please paint a fox')
  await box.press('Enter')
  await expect(page.getByText('Your fox is ready.')).toBeVisible()
  expect(fs.existsSync(path.join(L.project, 'generated', 'a-red-fox.png'))).toBe(true)
})

test('ComfyUI: remove an imported workflow', async () => {
  const { page } = L
  await openPanel(page, 'Context')
  await openPanel(page, 'Models & Endpoints')
  const model3d = page.getByLabel('3D generation workflow')
  await expect(model3d).toHaveValue('image to mesh')
  await page.getByRole('button', { name: 'Remove workflow image to mesh' }).click()
  const dialog = page.getByRole('dialog', { name: 'Remove workflow' })
  await expect(dialog).toContainText('3D generation goes back to Off')
  await dialog.getByRole('button', { name: 'Remove', exact: true }).click()
  await expect(page.locator('.row.small b', { hasText: /^image to mesh$/ })).toHaveCount(0)
  await expect(model3d).toHaveValue('')
  await expect.poll(configText).not.toMatch(/model3d_workflow/)
  expect(fs.existsSync(path.join(L.home, 'comfyui', 'image to mesh.json'))).toBe(false)
  // the other role keeps its workflow
  await expect(page.getByLabel('Image generation workflow')).toHaveValue('txt2img')
})

test('ComfyUI behind an auth proxy: the API key is stored encrypted and sent', async () => {
  const m = await startMock([{ when: {}, reply: { kind: 'text', text: 'OK' } }], { comfy: true, comfyApiKey: 's3cret-key' })
  const l = await launch({ mockUrl: m.url })
  try {
    const { page } = l
    await engineReady(page)
    await openPanel(page, 'Models & Endpoints')
    await page.getByLabel('Server URL').fill(m.comfyUrl!)
    await page.getByLabel('Server URL').press('Enter')
    await expect(page.getByText('HTTP 401 Unauthorized: the server needs an API key')).toBeVisible()

    const key = page.getByLabel('API key', { exact: true })
    await key.fill('s3cret-key')
    await key.press('Enter')
    await expect(page.getByText('Connected · ComfyUI 0.3.60-mock')).toBeVisible()
    await expect(page.getByTestId('comfy-saved')).toHaveText('2 workflows saved in ComfyUI: pick one under Image generation or 3D generation above.')
    await expect(key).toHaveAttribute('placeholder', /saved/)
    await page.getByRole('heading', { name: 'ComfyUI' }).scrollIntoViewIfNeeded()
    await page.screenshot({ path: path.join(SHOTS, 'comfyui-api-key.png') })
    // encrypted in secrets.json, never in config.toml
    expect(fs.readFileSync(path.join(l.home, 'config.toml'), 'utf8')).not.toContain('s3cret-key')
    const secrets = fs.readFileSync(path.join(l.home, 'secrets.json'), 'utf8')
    expect(secrets).toContain('comfyui:api_key')
    expect(secrets).not.toContain('s3cret-key')

    // another header: the mock wants Bearer, so the key is rejected there
    await page.getByLabel('Key header').fill('X-API-Key')
    await page.getByLabel('Key header').press('Enter')
    await expect(page.getByText('HTTP 401 Unauthorized: the server rejected the API key')).toBeVisible()
    await expect.poll(() => fs.readFileSync(path.join(l.home, 'config.toml'), 'utf8')).toContain('api_key_header = "X-API-Key"')
    await page.getByLabel('Key header').fill('')
    await page.getByLabel('Key header').press('Enter')
    await expect(page.getByText('Connected · ComfyUI 0.3.60-mock')).toBeVisible()

    // the Comfy.org key for partner nodes (Ideogram): encrypted the same way
    const org = page.getByLabel('Comfy.org API key', { exact: true })
    await org.fill('comfyui-org-key')
    await org.press('Enter')
    await expect(page.getByText('Comfy.org API key saved')).toBeVisible()
    await expect(org).toHaveAttribute('placeholder', /saved/)
    const stored = fs.readFileSync(path.join(l.home, 'secrets.json'), 'utf8')
    expect(stored).toContain('comfyui:comfy_org_api_key')
    expect(stored).not.toContain('comfyui-org-key')
    expect((await rpc(page, 'comfyui/status')).hasComfyOrgKey).toBe(true)

    await page.getByRole('button', { name: 'Remove ComfyUI API key' }).click()
    await expect(page.getByText('HTTP 401 Unauthorized: the server needs an API key')).toBeVisible()
  } finally {
    await l.close()
    m.stop()
  }
})

test('ComfyUI templates: the ones the server can run, picked in one step', async () => {
  const m = await startMock(
    [
      { when: { last_role: 'user', last_user_contains: 'dog image' }, reply: { kind: 'tool_calls', calls: [{ name: 'generate_image', arguments: { prompt: 'A happy dog' } }] } },
      { when: { last_role: 'tool', last_user_contains: 'dog image' }, reply: { kind: 'text', text: 'Here is your dog.' } },
      { when: {}, reply: { kind: 'text', text: 'OK' } },
    ],
    { comfy: true, comfyNoSaved: true },
  )
  const l = await launch({ mockUrl: m.url })
  try {
    const { page } = l
    await engineReady(page)
    await openPanel(page, 'Models & Endpoints')
    await page.getByLabel('Server URL').fill(m.comfyUrl!)
    await page.getByLabel('Server URL').press('Enter')
    await expect(page.getByText('Connected · ComfyUI 0.3.60-mock')).toBeVisible()
    await expect(page.getByTestId('comfy-saved')).toContainText('Nothing is saved in ComfyUI yet')
    const summary = page.getByTestId('comfy-templates')
    await expect(summary).toContainText('5 ready on your ComfyUI, 2 templates need models or nodes it doesn’t have.')

    // nothing saved: the dropdowns offer the library's templates the server has everything for
    const image = page.getByLabel('Image generation workflow')
    const model3d = page.getByLabel('3D generation workflow')
    await expect(image.locator('optgroup[label="Saved in ComfyUI"]')).toHaveCount(0)
    await expect(image.locator('optgroup[label="Ready on your ComfyUI"] option')).toHaveText(['Ideogram 4.0 (ComfyUI-Ideogram4 nodes)', 'Ideogram v4 Int8: Text to Image'])
    await expect(image.locator('optgroup[label="Comfy.org partners (credits)"] option')).toHaveText(['1 more need a Comfy.org API key (ComfyUI section below)'])
    await expect(model3d.locator('optgroup[label="Ready on your ComfyUI"] option')).toHaveText(['Pixal3D (ComfyUI_RH_Pixal3D nodes)', 'Pixal3D & TRELLIS.2: Image to Model'])
    await summary.getByText('What the other templates need').click()
    await expect(summary).toContainText('Flux.1 Dev: Text to Image: flux1-dev.safetensors')
    await expect(summary).toContainText('Tripo: Image to Model: node TripoImageToModelNode')
    await page.getByRole('heading', { name: 'Roles' }).scrollIntoViewIfNeeded()
    await page.screenshot({ path: path.join(SHOTS, 'comfyui-templates.png') })

    // the node packs' own workflows (what a server with ComfyUI-Ideogram4 and ComfyUI_RH_Pixal3D runs)
    await image.selectOption({ label: 'Ideogram 4.0 (ComfyUI-Ideogram4 nodes)' })
    await expect(page.getByText('Image generation now uses Ideogram 4.0 (ComfyUI-Ideogram4 nodes)')).toBeVisible()
    await expect(image).toHaveValue('Ideogram 4.0 (ComfyUI-Ideogram4 nodes)')
    await model3d.selectOption({ label: 'Pixal3D (ComfyUI_RH_Pixal3D nodes)' })
    await expect(model3d).toHaveValue('Pixal3D (ComfyUI_RH_Pixal3D nodes)')
    const config = () => fs.readFileSync(path.join(l.home, 'config.toml'), 'utf8')
    await expect.poll(config).toMatch(/image_workflow = "Ideogram 4.0 \(ComfyUI-Ideogram4 nodes\)"/)
    await expect.poll(config).toMatch(/model3d_workflow = "Pixal3D \(ComfyUI_RH_Pixal3D nodes\)"/)

    // with a Comfy.org key the partner templates show up too
    const org = page.getByLabel('Comfy.org API key', { exact: true })
    await org.fill('comfyui-org-key')
    await org.press('Enter')
    await expect(image.locator('optgroup[label="Comfy.org partners (credits)"] option')).toHaveText(['Ideogram v4: Text to Image (API)'])

    // and "generate me a dog image" runs Ideogram 4.0 on ComfyUI
    await page.getByRole('button', { name: 'Back to app' }).click()
    const t = await rpc(page, 'thread/start', { cwd: l.project, name: 'Dog' })
    await page.evaluate((id) => (window as any).__odexStore.getState().selectThread(id), t.thread.id)
    const box = page.getByRole('textbox', { name: 'Message' })
    await box.fill('generate me a dog image')
    await box.press('Enter')
    await expect(page.getByText('Here is your dog.')).toBeVisible()
    expect(fs.existsSync(path.join(l.project, 'generated', 'a-happy-dog.png'))).toBe(true)
  } finally {
    await l.close()
    m.stop()
  }
})

test('an endpoint that needs an API key is still connected after a restart', async () => {
  const m = await startMock([{ when: {}, reply: { kind: 'text', text: 'OK' } }], { apiKey: 'sk-e2e-endpoint' })
  let l = await launch({ mockUrl: m.url })
  try {
    let { page } = l
    await engineReady(page)
    await openPanel(page, 'Models & Endpoints')
    // no key yet: the endpoint says so
    await expect(page.getByText(/^unauthorized/)).toBeVisible()
    await page.getByRole('button', { name: 'Edit', exact: true }).click()
    const dialog = page.getByRole('dialog')
    await dialog.getByLabel('API key').fill('sk-e2e-endpoint')
    await dialog.getByRole('button', { name: 'Save', exact: true }).click()
    await expect(dialog).toHaveCount(0)
    await expect(page.getByLabel('healthy')).toBeVisible()
    await expect(page.getByText(/^unauthorized/)).toHaveCount(0)
    // encrypted in secrets.json, never in config.toml
    expect(fs.readFileSync(path.join(l.home, 'config.toml'), 'utf8')).not.toContain('sk-e2e-endpoint')
    const secrets = fs.readFileSync(path.join(l.home, 'secrets.json'), 'utf8')
    expect(secrets).toContain('provider:mock:api_key')
    expect(secrets).not.toContain('sk-e2e-endpoint')

    const connected = async () => {
      // what the page shows on its own: no Refresh, no re-entering the key
      await expect(page.getByLabel('healthy')).toBeVisible()
      await expect(page.getByText(/^unauthorized/)).toHaveCount(0)
      const [endpoint] = (await rpc(page, 'provider/list')).providers
      expect(endpoint).toMatchObject({ id: 'mock', health: 'healthy', error: null, hasApiKey: true })
      expect((await rpc(page, 'model/list')).models.map((x: any) => x.key)).toEqual(['mock:mock-coder'])
    }

    // the engine alone (Settings → restart, or after a crash)
    await page.evaluate(() => (window as any).odex.restartEngine())
    await engineReady(page)
    await connected()

    // the whole app: quit, start again on the same profile
    await l.close({ keep: true })
    l = await launch({ reuse: l })
    page = l.page
    await engineReady(page)
    await openPanel(page, 'Models & Endpoints')
    await connected()
    await page.screenshot({ path: path.join(SHOTS, 'endpoint-key-after-restart.png') })
    // and it answers: the key goes out with the chat request too
    await expect.poll(async () => (await rpc(page, 'doctor/run', { providerId: 'mock', model: null, quick: true })).reports[0]?.checks.find((c: any) => c.id === 'streaming')?.status).toBe('pass')
  } finally {
    await l.close()
    m.stop()
  }
})

test('removing an endpoint removes its models, roles and settings right away', async () => {
  const other = await startMock([{ when: {}, reply: { kind: 'text', text: 'OK' } }], { models: ['other-model'] })
  const { page } = L
  try {
    await rpc(page, 'provider/upsert', { id: 'second', provider: { name: 'Second', base_url: `${other.url}/v1`, headers: {}, query_params: {}, enabled: true }, apiKey: null })
    await rpc(page, 'config/write', { edits: [{ keyPath: 'roles.utility', value: 'second:other-model' }, { keyPath: 'hidden_models', value: ['second:gone-model'] }] })
    await openPanel(page, 'Models & Endpoints')
    await page.getByRole('button', { name: 'Refresh' }).click()
    await expect(page.locator('tr', { hasText: 'second:other-model' })).toBeVisible()
    await expect(page.getByLabel('Utility model')).toHaveValue('second:other-model')

    await page.getByRole('button', { name: 'Remove Second', exact: true }).click()
    const confirm = page.getByRole('dialog')
    await expect(confirm).toContainText('the roles assigned to its models go with it')
    await confirm.getByRole('button', { name: 'Remove', exact: true }).click()
    // gone from the list and the role, without restarting
    await expect(page.locator('tr', { hasText: 'second:other-model' })).toHaveCount(0)
    await expect(page.getByLabel('Utility model')).toHaveValue('')
    await expect(page.getByLabel('Utility model').locator('option', { hasText: 'other-model' })).toHaveCount(0)
    expect((await rpc(page, 'model/list')).models.map((x: any) => x.providerId)).not.toContain('second')
    await expect.poll(configText).not.toMatch(/second/)

    // a role that names a model no endpoint offers is shown as that, not as unset
    await rpc(page, 'config/write', { edits: [{ keyPath: 'roles.utility', value: 'mock:not-served' }] })
    await page.getByRole('button', { name: 'Refresh' }).click()
    await expect(page.getByLabel('Utility model')).toHaveValue('mock:not-served')
    await expect(page.getByLabel('Utility model').locator('option:checked')).toHaveText('mock:not-served (unavailable)')
    await page.getByLabel('Utility model').selectOption('')
    await expect.poll(configText).not.toMatch(/not-served/)
  } finally {
    other.stop()
  }
})

// What a version that left a removed endpoint's settings behind hands over: the endpoint is healthy,
// its only model is on the removed list, and the roles name an endpoint that is gone. The app used
// to answer "No models: add an endpoint" and show the gone model as the selection.
test('the only model is on the removed list: the app says so and restores it where it is missed', async () => {
  const m = await startMock([{ when: {}, reply: { kind: 'text', text: 'Hello from the restored model.' } }])
  const l = await launch({
    config: [
      'permission_mode = "auto"',
      'hidden_models = ["mock:mock-coder", "gone:old-model"]',
      '',
      '[roles]',
      'main = "gone:old-model"',
      'utility = "gone:old-model"',
      '',
      '[model_providers.mock]',
      'name = "Mock vLLM"',
      `base_url = "${m.url}/v1"`,
      '',
      '[features]',
      'follow_up_suggestions = false',
      '',
    ].join('\n'),
  })
  const config = () => fs.readFileSync(path.join(l.home, 'config.toml'), 'utf8')
  try {
    const { page } = l
    await engineReady(page)

    // Settings: the endpoint is fine, the list is empty, and the page says why
    await openPanel(page, 'Models & Endpoints')
    await expect(page.getByLabel('healthy')).toBeVisible()
    await expect(page.getByText('Your endpoints serve one model, mock-coder, and it was removed from this list.')).toBeVisible()
    await expect(page.getByText('No models discovered.')).toHaveCount(0)
    await expect(page.getByText('· removed from the list')).toBeVisible()
    // the entry of the endpoint that is gone is not something to restore
    await expect(page.getByText('Removed models (1)')).toBeVisible()
    await expect(page.getByRole('button', { name: 'Restore mock:mock-coder' })).toBeVisible()
    await expect(page.getByLabel('Main model').locator('option:checked')).toHaveText('gone:old-model (unavailable)')
    await page.screenshot({ path: path.join(SHOTS, 'only-model-removed-settings.png'), fullPage: true })
    await page.getByRole('button', { name: 'Back to app' }).click()

    // Home: not "set up an endpoint", and the model of the endpoint that is gone is not the selection
    const notice = page.getByRole('status', { name: 'No model' })
    await expect(notice).toContainText('mock-coder, the only model Mock vLLM serves, was removed from the model list')
    await expect(page.getByText('No model endpoint is set up yet.')).toHaveCount(0)
    const chip = page.locator('[data-chip="model"]')
    await expect(chip).toHaveText('No model')
    await chip.click()
    const menu = page.getByRole('menu')
    await expect(menu.getByText('No models: add an endpoint')).toHaveCount(0)
    await page.screenshot({ path: path.join(SHOTS, 'only-model-removed-picker.png') })
    await menu.getByRole('menuitem', { name: /Restore mock-coder/ }).click()

    // back in the list and selected, the stale entries gone from config.toml with that write
    await expect(chip).toHaveText('mock-coder')
    await expect(notice).toHaveCount(0)
    await expect.poll(config).not.toMatch(/hidden_models = \[[^\]]/)
    expect((await rpc(page, 'model/list')).defaultModel).toBe('mock:mock-coder')
    const box = page.getByRole('textbox', { name: 'Message' })
    await box.fill('hello')
    await box.press('Enter')
    await expect(page.getByText('Hello from the restored model.')).toBeVisible()
    // the thread runs on it: no "model unavailable" notice about the stale Main role
    await expect(page.getByText(/is unavailable/)).toHaveCount(0)
  } finally {
    await l.close()
    m.stop()
  }
})

// A thread that names a model whose endpoint was removed runs on the default model. The thread says
// so (the engine's warning once it has checked, the composer's own notice before that) and offers it.
test('a thread whose model is gone says what it runs on instead', async () => {
  const { page } = L
  await page.getByRole('button', { name: 'Back to app' }).click().catch(() => {})
  const started = await rpc(page, 'thread/start', { model: 'gone:old-model' })
  await page.evaluate((id) => (window as any).__odexStore.getState().selectThread(id), started.thread.id)
  const warning = page.locator('.banner', { hasText: 'gone:old-model' })
  await expect(warning).toContainText(/falls back to mock-coder|run on mock-coder instead/)
  await warning.getByRole('button', { name: 'Use mock-coder' }).click()
  await expect(warning).toHaveCount(0)
  await expect(page.locator('[data-chip="model"]')).toHaveText('mock-coder')
})

import { test, expect, type Page } from '@playwright/test'
import fs from 'node:fs'
import path from 'node:path'
import { engineReady, host, launch, startMock } from './harness'

const openAccount = async (page: Page) => {
  await engineReady(page)
  await host(page, 'deeplink', 'odex://settings/models')
  await expect(page.getByRole('region', { name: 'Rogue account' })).toBeVisible()
}

async function startLogin(page: Page) {
  await page.getByRole('button', { name: 'Connect Rogue' }).click()
  await expect(page.getByText('Approve in your browser to finish connecting.')).toBeVisible()
  let link = ''
  await expect.poll(async () => {
    const opened = await host<string[]>(page, 'recorded', 'external')
    link = opened.find(u => u.includes('/odex/connect?')) ?? ''
    return link
  }).not.toBe('')
  const url = new URL(link)
  expect(url.pathname).toBe('/odex/connect')
  const query = url.searchParams
  expect(query.get('client_id')).toBe('odex-desktop')
  expect(query.get('code_challenge_method')).toBe('S256')
  expect(query.get('state')).toHaveLength(43)
  expect(query.get('code_challenge')).toHaveLength(43)
  expect(query.has('code_verifier')).toBe(false)
  expect(query.get('redirect_uri')).toMatch(/^http:\/\/127\.0\.0\.1:\d+\/callback$/)
  return url
}

test('canceling Rogue sign-in leaves vLLM untouched', async () => {
  const mock = await startMock([])
  const app = await launch({ mockUrl: mock.url })
  try {
    await openAccount(app.page)
    const config = path.join(app.home, 'config.toml')
    const original = fs.readFileSync(config, 'utf8')
    const url = await startLogin(app.page)
    if (!process.env.ODEX_ROGUE_DEMO) expect(url.origin).toBe('https://rogue.st')
    const redirect = url.searchParams.get('redirect_uri')!
    const forged = await fetch(redirect + '?code=invalid&state=unrelated')
    expect(forged.status).toBe(400)
    await app.page.getByRole('button', { name: 'Cancel', exact: true }).click()
    await expect(app.page.getByRole('button', { name: 'Connect Rogue' })).toBeEnabled()
    expect(fs.readFileSync(config, 'utf8')).toBe(original)
    await expect(app.page.getByText('Mock vLLM', { exact: true }).first()).toBeVisible()
  } finally {
    await app.close()
    mock.stop()
  }
})

// This opt-in integration fixture uses an isolated build whose ROGUE_API
// constant points to a local RI_DEMO server. Production has no URL override.
test.use({ channel: 'msedge' })
const demoTest = process.env.ODEX_ROGUE_DEMO ? test : test.skip
demoTest('approve in Rogue, upgrade a saved connection, then revoke only this device', async ({ page: browser }, info) => {
  const mock = await startMock([])
  let app = await launch({ mockUrl: mock.url, theme: 'dark' })
  try {
    await openAccount(app.page)
    await app.page.screenshot({ path: info.outputPath('connect.png') })
    const url = await startLogin(app.page)
    expect(url.origin).toMatch(/^http:\/\/127\.0\.0\.1:\d+$/)
    await browser.goto(url.href)
    const approve = browser.getByRole('button', { name: 'Allow and connect' })
    await expect(approve).toBeVisible()
    await approve.click({ trial: true, timeout: 5000 })
    await browser.screenshot({ path: info.outputPath('approve.png') })
    await browser.setViewportSize({ width: 360, height: 770 })
    expect(await browser.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(360)
    await approve.click()
    await expect(browser.getByText('Sign-in approved')).toBeVisible()
    await expect(app.page.getByText(/alex@example.com · Odex Desktop/)).toBeVisible()
    await expect(app.page.locator('.rogue-account [aria-label="Connected"]')).toBeVisible()
    await app.page.screenshot({ path: info.outputPath('connected.png') })
    const config = path.join(app.home, 'config.toml')
    expect(fs.readFileSync(config, 'utf8')).toContain('mock:mock-coder')
    expect(fs.readFileSync(config, 'utf8')).toContain('[model_providers.rogue-account]')
    for (const file of ['config.toml', 'secrets.json']) {
      expect(fs.readFileSync(path.join(app.home, file), 'utf8')).not.toMatch(/ri_[0-9a-f]{64}|alex@example.com/)
    }
    const keys = async () => {
      const response = await browser.request.get(url.origin + '/api/keys')
      return (await response.json() as { name: string; revoked_at?: number }[]).filter(k => k.name.startsWith('Odex Desktop') && !k.revoked_at)
    }
    expect(await keys()).toHaveLength(1)
    await app.close({ keep: true })
    // Simulate upgrading a linked account, keeping its original encrypted device key.
    const saved = fs.readFileSync(config, 'utf8')
    expect(saved).toContain(url.origin + '/v1')
    fs.writeFileSync(config, saved.replace(url.origin + '/v1', 'https://rogueintelligence.lol/v1'))
    app = await launch({ reuse: app })
    await openAccount(app.page)
    await expect(app.page.getByText(/alex@example.com · Odex Desktop/)).toBeVisible()
    await expect(app.page.locator('.rogue-account [aria-label="Connected"]')).toBeVisible()
    await app.page.getByRole('button', { name: 'Manage keys' }).click()
    await expect.poll(() => host<string[]>(app.page, 'recorded', 'external')).toContain('https://rogue.st/keys')
    await app.page.getByRole('button', { name: 'Disconnect', exact: true }).click()
    await app.page.getByRole('dialog').getByRole('button', { name: 'Disconnect', exact: true }).click()
    await expect(app.page.getByRole('button', { name: 'Connect Rogue' })).toBeEnabled()
    expect(await keys()).toHaveLength(0)
    const after = fs.readFileSync(config, 'utf8')
    expect(after).toContain('mock:mock-coder')
    expect(after).not.toContain('rogue-account')
  } finally {
    await app.close()
    mock.stop()
  }
})

demoTest('first run returns from browser login and offers Rogue models', async ({ page: browser }, info) => {
  const app = await launch({ onboarded: false })
  try {
    await engineReady(app.page)
    await app.page.screenshot({ path: info.outputPath('first-run.png') })
    const url = await startLogin(app.page)
    expect(url.origin).toMatch(/^http:\/\/127\.0\.0\.1:\d+$/)
    await browser.addInitScript(() => sessionStorage.setItem('ri-signed-out', '1'))
    await browser.goto(url.href)
    await expect(browser.getByText('Continue to Odex.', { exact: false })).toBeVisible()
    await browser.getByRole('button', { name: 'Open demo' }).click()
    await browser.getByRole('button', { name: 'Allow and connect' }).click()
    await expect(app.page.getByLabel('Main model (coding agent)')).toHaveValue(/^rogue-account:/)
    await app.page.getByRole('dialog').getByRole('button', { name: 'Continue' }).click()
    await expect(app.page.getByText(/automatic checks are off/)).toBeVisible()
    await app.page.getByRole('button', { name: 'Skip setup' }).click()
    await openAccount(app.page)
    const response = await browser.request.get(url.origin + '/api/keys')
    const key = (await response.json() as { id: string; name: string; revoked_at?: number }[]).find(k => k.name.startsWith('Odex Desktop') && !k.revoked_at)
    expect(key).toBeTruthy()
    expect((await browser.request.delete(url.origin + '/api/keys/' + key!.id)).status()).toBe(204)
    await app.page.getByRole('button', { name: 'Disconnect', exact: true }).click()
    await app.page.getByRole('dialog').getByRole('button', { name: 'Disconnect', exact: true }).click()
    await expect(app.page.getByRole('button', { name: 'Connect Rogue' })).toBeEnabled()
  } finally {
    await app.close()
  }
})

import { test, expect, type Page } from '@playwright/test'
import fs from 'node:fs'
import path from 'node:path'
import { ACCESS_TOKEN, startOAuthMcp, type OAuthMcp } from './fixtures/mcp-oauth-server'
import { engineReady, host, launch, type Launched } from './harness'

// Settings → MCP servers: signing in to an HTTP server that requires OAuth, against a local
// authorization server. The test plays the browser: Odex hands the authorization URL to the
// OS (recorded in e2e mode), and following it ends on Odex's loopback redirect listener.

let L: Launched
let server: OAuthMcp

test.beforeAll(async () => {
  server = await startOAuthMcp()
  L = await launch({})
  await engineReady(L.page)
})

test.afterAll(async () => {
  await L?.close()
  await server?.stop()
})

async function openPanel(page: Page, label: string): Promise<void> {
  const nav = page.getByRole('navigation', { name: 'Settings sections' })
  if (!(await nav.isVisible().catch(() => false))) await page.getByRole('button', { name: 'Settings', exact: true }).click()
  await nav.getByRole('button', { name: label, exact: true }).click()
  await expect(page.getByRole('heading', { level: 2, name: label })).toBeVisible()
}

test('MCP: sign in to an OAuth server, use it, sign out', async () => {
  const { page } = L
  await page.evaluate((url) => (window as any).odex.request('mcp/upsert', { name: 'secure', server: { url } }), server.mcpUrl)
  await openPanel(page, 'MCP servers')
  const card = page.getByTestId('mcp-server-secure')
  await expect(card.getByTestId('mcp-state')).toHaveText('Sign-in required', { timeout: 30_000 })
  expect(server.seen.unauthedCalls).toBeGreaterThan(0)
  expect(server.seen.authedCalls).toBe(0)

  // Sign in: Odex registers itself, builds the authorization URL and hands it to the browser
  await card.getByRole('button', { name: 'Sign in' }).click()
  await expect(page.getByText('Complete sign-in in your browser.')).toBeVisible()
  let authUrl = ''
  await expect
    .poll(async () => {
      const opened: string[] = await host(page, 'recorded', 'external')
      authUrl = opened.find((u) => u.startsWith(`${server.base}/auth/authorize?`)) ?? ''
      return authUrl
    })
    .not.toBe('')
  const asked = new URL(authUrl).searchParams
  expect(asked.get('response_type')).toBe('code')
  expect(asked.get('code_challenge_method')).toBe('S256')
  expect(asked.get('code_challenge')).toHaveLength(43)
  expect(asked.get('resource')).toBe(server.mcpUrl)
  expect(asked.get('redirect_uri')).toMatch(/^http:\/\/127\.0\.0\.1:\d+\/callback$/)
  expect(server.seen.registered).toEqual([asked.get('redirect_uri')])

  // the browser: approve, and follow the redirect back to Odex
  const landed = await fetch(authUrl)
  expect(landed.url).toContain('/callback?code=')
  expect(await landed.text()).toContain('Odex is connected')

  // signed in: the server connects and lists its tool
  await expect(card.getByTestId('mcp-state')).toHaveText('Ready', { timeout: 30_000 })
  await expect(card).toContainText('1 tool')
  await expect(card).toContainText('oauth-fixture 1.0.0')
  await expect(card.getByRole('button', { name: 'Sign in' })).toHaveCount(0)
  expect(server.seen.tokenGrants).toEqual(['authorization_code'])
  expect(server.seen.authedCalls).toBeGreaterThan(0)

  // the token file exists and, on Windows, is sealed by the OS: the token is not readable in it
  const tokens = fs.readFileSync(path.join(L.home, 'mcp_tokens.json'), 'utf8')
  expect(tokens.length).toBeGreaterThan(20)
  if (process.platform === 'win32') expect(tokens).not.toContain(ACCESS_TOKEN)

  // the tool is offered to the agent under the server's name
  const tools: Array<{ name: string }> = await page.evaluate(async () => {
    const r = await (window as any).odex.request('mcp/list', {})
    return r.servers.find((s: any) => s.name === 'secure').tools
  })
  expect(tools.map((t) => t.name)).toEqual(['whoami'])

  // a restart reconnects with the stored token, without another sign-in
  await card.getByRole('button', { name: 'Restart secure' }).click()
  await expect(card.getByTestId('mcp-state')).toHaveText('Ready', { timeout: 30_000 })
  expect(server.seen.authorize).toHaveLength(1)

  // sign out: the token is dropped and the server asks for sign-in again
  await card.getByRole('button', { name: 'Sign out' }).click()
  await expect(page.getByText('Signed out of secure')).toBeVisible()
  await expect(card.getByTestId('mcp-state')).toHaveText('Sign-in required', { timeout: 30_000 })
  await expect(card.getByRole('button', { name: 'Sign in' })).toBeVisible()
})

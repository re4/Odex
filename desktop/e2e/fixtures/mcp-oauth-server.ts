// A small MCP server over streamable HTTP that requires OAuth, together with its authorization
// server: discovery metadata, dynamic client registration, the authorization-code grant with
// PKCE, and refresh. It runs inside the test process (`startOAuthMcp`).
import crypto from 'node:crypto'
import http from 'node:http'
import type { AddressInfo } from 'node:net'

const ACCESS_TOKEN = 'e2e-access-token'

export interface OAuthMcp {
  /** The MCP endpoint to configure in Odex. */
  mcpUrl: string
  base: string
  /** What the server saw, for assertions. */
  seen: { registered: string[]; authorize: Record<string, string>[]; tokenGrants: string[]; authedCalls: number; unauthedCalls: number }
  stop(): Promise<void>
}

export async function startOAuthMcp(): Promise<OAuthMcp> {
  const seen: OAuthMcp['seen'] = { registered: [], authorize: [], tokenGrants: [], authedCalls: 0, unauthedCalls: 0 }
  /** code → { challenge, redirect } */
  const codes = new Map<string, { challenge: string; redirect: string }>()
  let base = ''

  const send = (res: http.ServerResponse, status: number, body: unknown, headers: Record<string, string> = {}) => {
    const text = typeof body === 'string' ? body : JSON.stringify(body)
    res.writeHead(status, { 'content-type': typeof body === 'string' ? 'text/plain' : 'application/json', ...headers })
    res.end(text)
  }
  const read = (req: http.IncomingMessage) =>
    new Promise<string>((resolve) => {
      let data = ''
      req.on('data', (c) => (data += c))
      req.on('end', () => resolve(data))
    })

  const mcp = (res: http.ServerResponse, msg: any) => {
    if (!msg.method) return send(res, 202, '')
    if (msg.method === 'initialize') {
      const result = { protocolVersion: '2025-06-18', capabilities: { tools: {} }, serverInfo: { name: 'oauth-fixture', version: '1.0.0' } }
      return send(res, 200, { jsonrpc: '2.0', id: msg.id, result }, { 'mcp-session-id': 'session-1' })
    }
    if (msg.id === undefined) return send(res, 202, '')
    const result =
      msg.method === 'tools/list'
        ? { tools: [{ name: 'whoami', description: 'Who is signed in', inputSchema: { type: 'object', properties: {} } }] }
        : msg.method === 'tools/call'
          ? { content: [{ type: 'text', text: 'signed in as e2e' }] }
          : msg.method === 'resources/list'
            ? { resources: [] }
            : msg.method === 'prompts/list'
              ? { prompts: [] }
              : {}
    send(res, 200, { jsonrpc: '2.0', id: msg.id, result })
  }

  const server = http.createServer(async (req, res) => {
    const url = new URL(req.url ?? '/', base)
    const route = `${req.method} ${url.pathname}`
    try {
      if (url.pathname === '/secure/mcp') {
        if (req.headers.authorization !== `Bearer ${ACCESS_TOKEN}`) {
          seen.unauthedCalls++
          const challenge = `Bearer realm="e2e", resource_metadata="${base}/.well-known/oauth-protected-resource/secure/mcp"`
          return send(res, 401, 'unauthorized', { 'www-authenticate': challenge })
        }
        if (req.method === 'DELETE') return send(res, 200, '')
        if (req.method !== 'POST') return send(res, 405, '')
        seen.authedCalls++
        return mcp(res, JSON.parse(await read(req)))
      }
      switch (route) {
        case 'GET /.well-known/oauth-protected-resource/secure/mcp':
          return send(res, 200, { resource: `${base}/secure/mcp`, authorization_servers: [`${base}/auth`], scopes_supported: ['mcp'] })
        case 'GET /.well-known/oauth-authorization-server/auth':
          return send(res, 200, {
            issuer: `${base}/auth`,
            authorization_endpoint: `${base}/auth/authorize`,
            token_endpoint: `${base}/auth/token`,
            registration_endpoint: `${base}/auth/register`,
            response_types_supported: ['code'],
            code_challenge_methods_supported: ['S256'],
          })
        case 'POST /auth/register': {
          const body = JSON.parse(await read(req))
          const redirect = String(body.redirect_uris?.[0] ?? '')
          seen.registered.push(redirect)
          return send(res, 201, { client_id: 'e2e-client', redirect_uris: [redirect] })
        }
        case 'GET /auth/authorize': {
          const q = Object.fromEntries(url.searchParams)
          seen.authorize.push(q)
          if (q.client_id !== 'e2e-client' || !seen.registered.includes(q.redirect_uri) || q.code_challenge_method !== 'S256') {
            return send(res, 400, 'bad authorization request')
          }
          const code = crypto.randomBytes(8).toString('hex')
          codes.set(code, { challenge: q.code_challenge, redirect: q.redirect_uri })
          // the "user" approves at once: back to the app's loopback listener
          return send(res, 302, '', { location: `${q.redirect_uri}?code=${code}&state=${encodeURIComponent(q.state)}` })
        }
        case 'POST /auth/token': {
          const f = Object.fromEntries(new URLSearchParams(await read(req)))
          seen.tokenGrants.push(f.grant_type)
          if (f.grant_type === 'authorization_code') {
            const issued = codes.get(f.code)
            codes.delete(f.code)
            const challenge = crypto.createHash('sha256').update(f.code_verifier ?? '').digest('base64url')
            if (!issued || issued.redirect !== f.redirect_uri || issued.challenge !== challenge) return send(res, 400, { error: 'invalid_grant' })
            return send(res, 200, { access_token: ACCESS_TOKEN, token_type: 'Bearer', expires_in: 3600, refresh_token: 'e2e-refresh' })
          }
          if (f.grant_type === 'refresh_token' && f.refresh_token === 'e2e-refresh') {
            return send(res, 200, { access_token: ACCESS_TOKEN, token_type: 'Bearer', expires_in: 3600 })
          }
          return send(res, 400, { error: 'invalid_grant' })
        }
        default:
          return send(res, 404, 'not found')
      }
    } catch (e) {
      send(res, 500, String(e))
    }
  })
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve))
  base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`
  return {
    base,
    mcpUrl: `${base}/secure/mcp`,
    seen,
    stop: () =>
      new Promise<void>((resolve) => {
        server.closeAllConnections?.()
        server.close(() => resolve())
      }),
  }
}

export { ACCESS_TOKEN }

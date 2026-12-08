---
name: security-review
description: Security review procedure for code covering injection, authentication and authorization, secrets, deserialization, path traversal, SSRF, unsafe shell use, crypto misuse and dependency risk, with impact, exploit precondition and fix for every finding. Use when asked for a security review or audit, or when a change touches input handling, auth, file access, outbound requests, process execution or cryptography.
---

# Security review

Report only vulnerabilities with a reachable path from attacker-controlled input to a dangerous operation. A pattern that looks dangerous but cannot be reached with untrusted data is not a finding.

## Method

1. Entry points. List where untrusted data enters the scope, such as HTTP parameters, headers, cookies, uploaded files, CLI arguments, environment, message queues, webhooks, files at user-controlled paths, database fields other users can write, and model or tool output.
2. Sinks. Search for dangerous operations (checklist below).
3. Trace. Follow each sink backward to an entry point and each entry point forward to sinks. Note every validation, encoding or permission check on the way and whether it can be bypassed.
4. Trust. Who can call this (anonymous, any user, admin, internal service), and what does the attacker gain beyond what they may already do?
5. Conclude. Reachable plus insufficient control is a finding. Anything else is dropped or listed briefly as hardening.

```sh
grep -rnE 'exec\(|system\(|popen|subprocess|shell=True|child_process|eval\(|new Function' src
grep -rnEi '(select|insert|update|delete) .*(\+|%s|\$\{|\.format\()' src
grep -rnE 'pickle\.loads?|yaml\.load\(|unserialize\(|ObjectInputStream|BinaryFormatter|Marshal\.load' src
grep -rnE 'innerHTML|dangerouslySetInnerHTML|v-html|document\.write' src
```

## Checklist

Injection

- SQL and NoSQL queries built by concatenation or string formatting with input. Fix with parameterized queries, and an allowlist for identifiers such as table, column and sort order, which cannot be parameters.
- Commands built as shell strings (`system`, `exec`, `shell=True`, backticks). Fix by passing an argument array without a shell, placing `--` before positional arguments and allowlisting values.
- XSS through unescaped HTML output, `innerHTML`, `dangerouslySetInnerHTML`, templates marked safe, or `javascript:` URLs in `href`. Fix with framework escaping, a maintained sanitizer for rich HTML and URL scheme checks.
- Also template injection, `eval`, dynamic import or require of input, regular expressions built from input (ReDoS), and CR LF injection into headers or logs.

Authentication and authorization

- Every new endpoint or handler enforces authentication on the server.
- Object-level checks (IDOR). `GET /orders/{id}` must verify that the order belongs to the caller. Look for lookups by id without an owner or tenant filter.
- Admin functions check the role on the server. Request bodies are not bound directly to models with fields such as `role`, `is_admin` or `owner_id` (mass assignment).
- Tokens and sessions. JWT signature and algorithm are verified, expiry is checked, secrets are not defaults. Cookies carry `HttpOnly`, `Secure` and `SameSite`. State-changing requests authenticated by cookie have CSRF protection.
- Secrets are compared in constant time (`hmac.compare_digest`, `crypto.timingSafeEqual`).
- Login, password reset, one-time codes and expensive endpoints are rate limited.

Secrets

- Hardcoded keys, tokens, passwords or connection strings in code, tests, configuration, CI files or container images.
- Secrets written to logs, error messages, URLs, client bundles or analytics.
- `.env` or key files added to the repository. A committed secret must be rotated.

Deserialization and parsing

- `pickle`, `yaml.load` without a safe loader, Java native serialization, .NET BinaryFormatter, PHP `unserialize` and Ruby `Marshal` on untrusted data give code execution. Fix with JSON or a safe loader plus schema validation.
- XML parsers with external entities enabled (XXE). Archive extraction without path checks (zip slip) or size limits. Recursive merging of JSON into objects (prototype pollution).

Path traversal and files

- Input joined into a path. Think of `../`, absolute paths, symlinks, URL-encoded dots, backslashes and drive letters on Windows. Fix by resolving to a canonical path and verifying it lies inside the allowed root, or by mapping ids to names on the server.

```python
root = Path(base).resolve()
target = (root / user_name).resolve()
if not target.is_relative_to(root):
    raise PermissionError(user_name)
```

- Uploads are checked by content and size, stored outside the web root under generated names, and never executed.
- Temporary files with predictable names, and files created with permissions that are too broad.

SSRF and outbound requests

- The server fetches a URL taken from input (webhooks, importers, image proxies, PDF renderers). Targets are `127.0.0.1`, `169.254.169.254` (cloud metadata), internal hosts and `file://`.
- Fix with an allowlist of hosts and schemes. Resolve the name, reject private and link-local ranges, connect to the address that was validated, and check again after every redirect or disable redirects.
- Open redirects through parameters such as `next` or `return_to`. Allow only relative paths or allowlisted hosts.

Crypto misuse

- MD5 or SHA-1 for security purposes. Fast or unsalted hashes for passwords (use argon2id, scrypt or bcrypt). ECB mode, static or reused IV or nonce, encryption without authentication (use AES-GCM or ChaCha20-Poly1305), home-made algorithms.
- `Math.random`, `rand()` or `random.random()` for tokens, ids or passwords. Use `secrets`, `crypto.randomBytes` or the OS generator.
- TLS verification switched off (`verify=False`, `rejectUnauthorized: false`, `InsecureSkipVerify`).

Dependencies and configuration

- For a new dependency, check that it is the real and maintained package (typosquatting), that it is pinned in the lockfile, and whether it runs install scripts.
- Run the ecosystem audit when it is available (`npm audit`, `pip-audit`, `cargo audit`, `govulncheck ./...`). Report an advisory only when the vulnerable functionality is used.
- Debug mode, permissive CORS (reflected origin or wildcard together with credentials), default credentials, verbose errors sent to clients.

Memory safety (C, C++, unsafe Rust). Unchecked lengths in copy and index operations, integer overflow in size calculations, use after free, format strings taken from input.

## Finding format

```text
[High] Path traversal in export download - src/api/export.py:57
Impact: any logged-in user can read every file the service account can read.
Precondition: authenticated user. The `name` query parameter goes unchecked into os.path.join(EXPORT_DIR, name).
Path: GET /export?name=../../etc/passwd -> download() line 52 -> open() line 57.
Fix: resolve the joined path and reject it unless it lies inside EXPORT_DIR, or look the file up by export id.
```

Every finding has a location, the impact (what the attacker gains), the exploit precondition (who, with which access and input), the data path and a concrete fix. Severity combines impact with how easy the precondition is to meet.

## Rules

- No theoretical findings. If you cannot show the path from input to sink, do not report it as a vulnerability.
- Before reporting a missing control, check middleware, decorators, framework defaults and gateway configuration.
- Test code, examples and development tooling count only if they ship or contain real secrets.
- Demonstrate with a minimal request or input at most. No working exploit chains, and no testing against systems you were not asked to test.
- If nothing reachable is found, say so and list what was covered and what was out of scope.

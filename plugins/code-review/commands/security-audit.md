---
description: Security review of the current changes or a named area, findings only
argument-hint: [path or feature to audit]
---
Do a security review. Scope from the user (if empty, review the uncommitted changes, or the branch diff against the default branch when the tree is clean): $ARGUMENTS

1. State the scope in one line (which files, diff or feature).
2. List the entry points for untrusted data in scope and how trusted each caller is.
3. Search the scope for dangerous sinks: query building, shell and process execution, file paths, deserialization, outbound requests, HTML output, crypto and random number use.
4. Trace each sink back to its input and note every check on the way. Follow the security-review skill checklist: injection, authentication and authorization, secrets, deserialization, path traversal, SSRF, unsafe shell use, crypto misuse, dependency risk.
5. Check middleware, framework defaults and configuration before reporting a missing control.
6. Look for secrets in the diff and in newly added files.

Do not modify files, do not run exploits against live systems, and do not send project code or data to external services.

Report only issues with a reachable path. For each one give severity, `path:line`, impact, exploit precondition, the data path from input to sink, and a concrete fix. List hardening suggestions separately and briefly. If nothing exploitable was found, say so, and list what was covered and what was out of scope.

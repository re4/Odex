---
name: commit-messages
description: Rules for writing git commit messages and deciding what belongs in a commit, covering inspection of the staged diff, one logical change per commit, subject and body format, Conventional Commits and what must never be committed. Use when about to run git commit, when asked to write or improve a commit message, or when splitting changes into commits.
---

# Commit messages

## Before writing anything

```sh
git status --short
git diff --staged --stat
git diff --staged
git log --oneline -15      # the repository's message style
```

- The message describes the staged diff, not what you remember doing. Read the diff.
- If nothing is staged, do not run `git add -A` or `git add .` on your own. Show the candidates and ask, or stage only the files that belong to the change the user named.
- Match the style of the history (prefixes, capitalization, ticket ids, language).

## What goes in one commit

- One logical change, such as a fix, a feature step, a refactor or a formatting pass. If the subject needs "and", split it.
- Refactoring and behavior changes go in separate commits. So do formatting-only changes.
- Each commit should build and pass the tests on its own.
- Stage by file with `git add <path>` and unstage with `git restore --staged <path>`.
- `git add -p` needs an interactive terminal. To stage part of a file without one, write the wanted hunks to a patch file and run `git apply --cached <patch>`, or ask the user to stage the hunks.

## Never commit

- Secrets, such as `.env` files, private keys (`*.pem`, `id_rsa`), tokens, passwords, cloud credentials.
- Build output, dependency folders, editor and OS files, logs, large binaries, local configuration.
- Unrelated changes that happen to be in the working tree, including someone else's work in progress.
- Debug prints, commented-out code and temporary files you created while working.

Scan the staged diff before committing:

```sh
git diff --staged --name-only
git diff --staged | grep -nEi 'api[_-]?key|secret|passw(or)?d|token|BEGIN [A-Z ]*PRIVATE KEY|AKIA[0-9A-Z]{16}'
```

A real hit is a stop. Unstage the file and tell the user. If a secret is already in a commit, say that it must be rotated, because removing it from history is not enough.

## Format

```text
<subject in the imperative, at most 72 characters, no trailing period>

<body: why the change was needed and what it does at a high level,
wrapped at 72 columns>

<trailers such as "Fixes #123">
```

- Subject in the imperative mood. "Fix crash when config is empty", not "Fixed" or "Fixes". It should complete the sentence "If applied, this commit will ...".
- Be specific about the behavior, not the file. Bad subjects are "Update utils.py", "Fix bug", "WIP", "Address review comments".
- The body explains why, not what the diff already shows. Mention the cause of the bug, a rejected alternative, and anything that would surprise a reviewer. Trivial changes need no body.
- One blank line between subject and body.
- Reference issues the way the repository does (`Fixes #12`, `Refs ABC-123`).
- No emojis and no phrases such as "this commit" or "small fix".

## Conventional Commits

Use them only if `git log` shows that the repository already does (recent subjects look like `type(scope): subject`). Otherwise write plain subjects.

- Types are `feat`, `fix`, `docs`, `refactor`, `perf`, `test`, `build`, `ci`, `chore`, `revert`.
- Use scopes the way the history does, for example `fix(parser): handle empty input`.
- Mark a breaking change with `!` (`feat(api)!: drop v1 endpoints`) and a `BREAKING CHANGE: <what changed and how to migrate>` footer.

## Committing

```sh
git commit -m "Fix crash when config file is empty" -m "load_config() returned None for a zero-byte file and callers
dereferenced it. Return the default config instead and log a warning."
```

- For a long body, write the message to a temporary file outside the repository and run `git commit -F <file>`. This avoids shell quoting problems.
- Do not use `--no-verify`. If a hook fails, read its output, fix the cause, stage the fix and commit again.
- Do not `--amend`, rebase or force-push unless the user asked. A new commit is the default, also for fixing your own previous commit. Never amend a commit that was already pushed.
- Do not push unless asked.
- Do not change git configuration such as `user.name` or `user.email`.
- Afterwards run `git log -1 --stat` and `git status --short` to confirm what went in and what is left.

## Examples

Good:

```text
Reject negative quantities in cart API

The endpoint passed quantity straight to the price calculation, so
a negative value produced a credit. Validate at the boundary and
return 400. Adds a regression test.

Fixes #482
```

Improving weak subjects:

- "fixed stuff" becomes "Fix off-by-one in pagination cursor"
- "Update README.md" becomes "Document the --offline flag in README"
- "Refactor and add retry" becomes two commits

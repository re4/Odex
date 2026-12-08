---
name: changelog-writing
description: How to write changelog and release note entries in Keep a Changelog structure with user-facing wording, breaking changes first and links to issues and pull requests where they exist. Use when creating or updating CHANGELOG.md, preparing release notes or summarizing commits for users.
---

# Changelog writing

A changelog is for people who use the project and must decide whether and how to upgrade. It is not the git log.

## File structure (Keep a Changelog)

```markdown
# Changelog

All notable changes to this project are documented in this file.
The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added
- Export to CSV from the report view (#214)

## [1.4.0] - 2026-03-02

### Changed
- **Breaking:** `connect()` now requires an explicit `timeout`. Pass `timeout=30` to keep the old behavior (#198)

### Fixed
- Crash when the config file is empty (#205)
```

- Newest release at the top, with the `Unreleased` section always first.
- Version headings have the form `## [x.y.z] - YYYY-MM-DD`.
- The groups come in this order, and empty groups are left out: Added, Changed, Deprecated, Removed, Fixed, Security.
- Compare-link reference lines at the bottom (`[1.4.0]: <compare URL>`) are added only when the file already has them or the remote URL is known from `git remote get-url origin`. Never invent a URL.
- If the project's changelog already uses another format, keep that format.

## What goes in

- Include new features, behavior changes, deprecations, removals, bug fixes users could notice, security fixes, changed requirements (runtime version, operating system, dependencies users must update), changes to configuration, CLI or API, and notable performance changes.
- Leave out refactoring, test and CI changes, formatting, internal renames, dependency bumps without user effect, and merge commits.
- When unsure, ask whether a user would notice or need to act. If yes, include it.

## Gathering changes

```sh
git describe --tags --abbrev=0                         # last release tag
git log --no-merges --format="%h %s" v1.4.0..HEAD
git log --no-merges --format="%h %s%n%b" v1.4.0..HEAD  # with bodies, for breaking change notes and issue references
gh pr list --state merged --limit 100                  # if gh is available
```

- Read the diff when a subject is vague. Several commits for one feature become one entry.
- With Conventional Commits, `feat` maps to Added, `fix` to Fixed, `perf` to Changed, and `!` or a `BREAKING CHANGE` footer marks a breaking change. `docs`, `test`, `ci`, `chore` and `style` are usually left out.
- A change that was added and reverted within the same unreleased range is not listed at all.

## Wording

- Describe the effect for the user, not the code change.
  - Commit "refactor TokenCache to use LRU, fix eviction" becomes "Fixed sign-in sessions being dropped after 100 requests, which forced users to log in again (#231)".
  - Commit "add --json flag to list cmd" becomes "`list --json` prints machine-readable output".
- One line per entry, starting with a capital letter, in the same tense as the existing entries.
- Name things as users know them (command, option, screen, API function in backticks), not internal class names.
- Fixed entries say what was wrong in user terms ("Fixed crash when ..."), not "Fixed bug in parser".
- No vague entries such as "Various improvements", "Bug fixes" or "Updated dependencies".
- No author names unless the project's changelog credits contributors.

## Breaking changes

- They come first in the release section, at the top of their group with a bold `**Breaking:**` prefix, or in a leading subsection if the file has one.
- Each one says what changed, who is affected and exactly how to migrate (old form, new form, with code or command).
- Also breaking are removed or renamed flags, config keys and endpoints, changed defaults, changed output formats that scripts parse, a raised minimum runtime version, and required data migrations.
- Deprecated entries name the replacement and, if known, the version of removal.
- Security entries say what was affected and how severe it is in plain words, with the advisory or CVE id if one exists, and without exploit detail.

## Links and references

- Keep issue and PR references that appear in commits or PR titles, in the form `(#123)`. Use full links only if the file already does.
- Never invent issue numbers, PR numbers, CVE ids, dates or versions. If there is no number, there is no reference.

## Versions and releases

- Do not choose or bump a version number unless asked. New entries go under `Unreleased`.
- When the user cuts a release, rename the `Unreleased` content to the new version heading with the release date, add a fresh empty `Unreleased` section, and update compare links if present.
- Semantic Versioning hint to offer, not impose: a breaking change means major, Added means minor, only Fixed means patch.
- Do not rewrite or reorder published release sections, except to correct factual errors when asked.

## Final check

- [ ] every entry is understandable without reading the code
- [ ] breaking changes come first, each with migration steps
- [ ] groups are in the standard order and none is empty
- [ ] no invented references, and dates are in ISO format
- [ ] existing entries are untouched

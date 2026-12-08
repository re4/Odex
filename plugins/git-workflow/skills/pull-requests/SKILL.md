---
name: pull-requests
description: Guidance for preparing pull requests, covering branch naming, keeping changes small, splitting large work, a description structured as what, why, how tested and risks, and the gh CLI. Use when creating a branch for review, opening or updating a pull request, or writing a PR title and description.
---

# Pull requests

## Branch

- Do not prepare a PR on the default branch. Create a branch from the up-to-date base.

```sh
git fetch origin
git switch -c fix/empty-config-crash origin/main
```

- Name it `<type>/<short-kebab-summary>`, with an issue id if the team uses them, for example `feat/1234-export-csv`, `fix/login-redirect-loop`, `chore/bump-deps`.
- Lowercase, hyphens, no spaces, under about 50 characters.
- Follow the pattern of existing remote branches (`git branch -r`) when there is one.

## Find the base and read the change

```sh
git symbolic-ref --short refs/remotes/origin/HEAD   # default branch, e.g. origin/main
git log --oneline origin/main..HEAD                 # commits in the PR
git diff --stat origin/main...HEAD                  # three dots = diff from the merge base
git diff origin/main...HEAD
```

Describe the whole diff against the base, not only the last commit. Uncommitted changes are not part of the PR.

## Size

- One purpose per PR. Aim for under about 400 changed lines, not counting generated files and lockfiles.
- It should be split when the description needs "also", when it touches unrelated modules, when it mixes renames or refactoring with behavior changes, or when it mixes dependency bumps with features.

## How to split

1. Mechanical changes first (renames, moves, formatting, dependency bumps). They are easy to approve.
2. Refactoring that prepares the change, with no behavior change.
3. The behavior change with its tests.
4. Follow-ups such as cleanup and docs.

Techniques:

- Stacked branches. Create `part-2` from `part-1` and state the dependency in the description ("Depends on #41").
- Move existing commits with `git switch -c part-1 origin/main` followed by `git cherry-pick <sha>`.
- Land an incomplete feature behind a flag, or as tested code that is not yet called.
- Every PR in the series must leave the build green.

## Title

- Same rules as a commit subject. Imperative, specific, at most 72 characters. Use Conventional Commits only if the repository does.
- Repositories that squash-merge use the PR title as the commit subject, so make it final quality.

## Description

Use the repository's template when one exists (`.github/pull_request_template.md`, `.github/PULL_REQUEST_TEMPLATE/`, `docs/pull_request_template.md`). Otherwise:

```markdown
## What
One to three sentences or bullets. The behavior change as a user or caller sees it.

## Why
The problem, with a link to the issue (Fixes #123). Why this approach and not the obvious alternative.

## How tested
- Commands that were run, with results (`cargo test -p parser`, 212 passed)
- Manual steps performed
- What was not tested

## Risks
Migration, compatibility, performance, rollout and rollback notes, or "None known".
```

- Claim only tests that were really run, and give the command.
- Put breaking changes in the first lines, with migration steps.
- Point out what reviewers must look at closely and what was left out on purpose.
- Add screenshots or before and after output for UI and CLI changes.
- Do not narrate the diff file by file.

## gh CLI

Check with `gh --version` and `gh auth status`. If `gh` is missing or not logged in, print the title and description for the user to paste. Do not attempt to log in.

```sh
git push -u origin HEAD                 # only when the user asked to push
gh pr create --base main --title "Fix crash on empty config" --body-file pr-body.md
gh pr create --draft --fill             # draft, title and body taken from the commits
gh pr view --web
gh pr status
gh pr checks
gh pr diff 123
gh pr view 123 --comments
gh pr edit 123 --body-file pr-body.md
```

- Pushing and creating a PR publish the work. Do it only when asked. Never merge, close or approve a PR unless asked.
- Write the body to a file and pass `--body-file` to avoid shell quoting problems. Keep that file out of the commit.
- Do not mention people with `@name` or request reviewers unless the user named them.

## Before asking for review

- [ ] the branch is up to date with the base, or conflicts are resolved
- [ ] build, linter and tests pass locally
- [ ] no debug code, unrelated files or secrets in the diff
- [ ] new behavior has tests, and docs or changelog are updated where the repository expects it
- [ ] the description matches the final diff

## During review

- Answer each comment with a follow-up commit and a short reply saying what changed. Do not force-push during review unless the repository's practice is to rebase.
- Disagree with reasons. Leave other people's threads for them to resolve.

---
description: Write a pull request title and description for the current branch
argument-hint: [base branch]
---
Write a pull request title and description for the current branch. Base branch from the user (if empty, detect the default branch from `origin/HEAD`, then fall back to `main`, then `master`): $ARGUMENTS

1. Run `git status --short` and `git branch --show-current`. Mention uncommitted changes, since they are not part of the PR.
2. Read `git log --oneline <base>..HEAD`, `git diff --stat <base>...HEAD` and the full `git diff <base>...HEAD`.
3. If the branch has no commits ahead of the base, say so and stop.
4. Look for a PR template (`.github/pull_request_template.md` or `.github/PULL_REQUEST_TEMPLATE/`) and use it when present. Otherwise use the sections What, Why, How tested and Risks.
5. Write the title: imperative, specific, at most 72 characters, in the style of the repository's history.
6. Under How tested, list only checks that were really run, with the command. If nothing was run, write "Not run" and suggest the commands.
7. Point out breaking changes, migrations and anything reviewers should check closely. If the diff mixes unrelated changes, suggest how to split it.

Print the title and the description as a markdown block in chat. Do not push, do not create the PR and do not write files.

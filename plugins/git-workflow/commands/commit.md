---
description: Commit the staged changes with a well-formed message
argument-hint: [extra instructions]
---
Create a git commit for the staged changes. Extra instructions from the user (may be empty): $ARGUMENTS

1. Run `git status --short`, `git diff --staged --stat` and `git diff --staged`. Read the full staged diff.
2. If nothing is staged, do not stage anything yourself. List the modified and untracked files, say which ones look like one logical change, and ask the user what to stage. Stop there, unless the instructions above say explicitly what to stage.
3. Check the staged diff for secrets, credentials, build output, large binaries and files unrelated to the change. If you find any, do not commit and report them.
4. Run `git log --oneline -15` and match the repository's message style. Use Conventional Commits only if the history does.
5. If the staged diff contains more than one unrelated change, say so and propose a split before committing.
6. Write the message: an imperative subject of at most 72 characters, a blank line, and a body explaining why when the change is not trivial.
7. Commit without `--no-verify`. Do not amend, do not push and do not change git configuration. If a hook fails, show its output and stop unless the fix is clearly part of the staged change.
8. Run `git log -1 --stat` and `git status --short`.

Report the commit hash and subject, and list what remains uncommitted.

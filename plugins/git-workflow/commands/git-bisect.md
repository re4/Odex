---
description: Bisect to the first bad commit using a test command
argument-hint: <failing command> [good ref]
---
Find the first bad commit with `git bisect`. The user's input is a command that fails on bad commits, optionally followed by a known good ref: $ARGUMENTS

1. If no command was given, ask for one and stop. If it is unclear where the command ends and the good ref begins, ask.
2. Require a clean working tree (`git status --short`). If it is dirty, stop and ask the user to commit or stash. Do not stash or discard anything for them.
3. Record the starting point with `git branch --show-current` and `git rev-parse HEAD`.
4. Run the command on the current commit and confirm that it fails. If it passes, stop and report that HEAD is not bad.
5. Use the good ref that was given. Without one, try the latest tag and then older tags, and run the command there to prove that it passes.
6. Run `git bisect start`, `git bisect bad`, `git bisect good <ref>`, then `git bisect run <command>`. Exit code 0 means good, 125 means skip, any other code from 1 to 127 means bad. If a build step is needed, wrap everything in a small script that exits 125 when the build fails.
7. Read the line that names the first bad commit, keep the output of `git bisect log`, and show the commit with `git show --stat`.
8. Always run `git bisect reset` afterwards, also after a failure or interruption, and confirm with `git status` that the original branch is checked out again.

Report the first bad commit (hash, date, subject), the files it touched, the likely cause according to its diff, and the number of bisect steps. Do not fix or revert anything unless asked.

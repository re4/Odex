---
name: git-recovery
description: Safe recovery from git mistakes, covering reflog, undoing commits with revert or reset, restoring files, resolving merge and rebase conflicts step by step, bisect and stash. Use when a commit, merge, rebase, reset or branch deletion went wrong, when conflicts must be resolved, or when a regression has to be located in history.
---

# Git recovery

## Rule zero

Before any command that can discard work, state exactly what will be lost and ask the user.

| Command | What it discards |
| --- | --- |
| `git reset --hard [ref]` | all uncommitted changes to tracked files, and commits after `ref` leave the branch |
| `git restore <path>`, `git checkout -- <path>` | uncommitted changes in those files, not recoverable |
| `git clean -fd` (with `-x` also ignored files) | untracked files, not recoverable |
| `git stash drop`, `git stash clear` | stashed work |
| `git branch -D <name>` | the branch pointer (commits stay in the reflog for a while) |
| `git push --force` | remote commits that are not in your branch |
| `git rebase`, `git commit --amend` | rewrite history, old commits remain only in the reflog |

First aid before anything risky:

```sh
git status
git stash list
git branch backup-before-recovery     # cheap pointer to the current commit
```

Uncommitted changes are not protected by the reflog. Save them first with a commit on a temporary branch or `git stash push -u -m "before recovery"`.

## Reflog, finding lost commits

```sh
git reflog -20                  # where HEAD has been
git reflog show <branch>
git branch rescued <sha>        # make a lost commit reachable again
git reset --hard "HEAD@{1}"     # undo the last HEAD move (rule zero applies)
```

- A commit lost through reset, amend, rebase or branch deletion is still in the reflog (about 90 days by default, 30 for unreachable commits).
- Changes that were never committed are not in the reflog. Content that was staged once may show up in `git fsck --lost-found`.

## Undoing a commit

| Situation | Use |
| --- | --- |
| Commit is pushed or shared | `git revert <sha>` (a new commit that undoes it) |
| Pushed merge commit | `git revert -m 1 <merge-sha>` |
| Local only, keep the changes staged | `git reset --soft HEAD~1` |
| Local only, keep the changes unstaged | `git reset HEAD~1` |
| Local only, throw the changes away | `git reset --hard HEAD~1` (rule zero) |
| Only the message is wrong, not pushed | `git commit --amend` (ask first) |
| Committed on the wrong branch, not pushed | `git branch <right-branch>`, then `git reset --hard HEAD~1` on the wrong one |
| One file back to an older version | `git restore --source=<sha> -- <path>` |
| Unstage a file | `git restore --staged <path>` |

When unsure whether a commit was pushed, check with `git branch -r --contains <sha>` and default to `revert`.

## Conflicts (merge, rebase, cherry-pick, stash pop)

1. `git status` names the operation in progress and the unmerged paths.
2. Read each conflicted file completely. The markers look like this.

```text
<<<<<<< HEAD
version on the current side ("ours")
=======
incoming version ("theirs")
>>>>>>> other-branch
```

3. Understand both sides. `git log --merge -p -- <path>` shows the commits that conflict. `git show :1:<path>` is the common base, `:2:` ours, `:3:` theirs.
4. Edit to the intended result, which often combines both sides, and remove every marker. Take one whole side (`git checkout --ours <path>` or `--theirs`) only when the other side is truly obsolete.
5. During a rebase the sides are swapped. "Ours" is the branch you rebase onto and "theirs" is your own commit being replayed.
6. `git add <path>` for each resolved file. Then `git diff --check` and a search for `<<<<<<<` to catch leftover markers.
7. Build and run the tests before continuing.
8. Continue with `git merge --continue`, `git rebase --continue` or `git cherry-pick --continue`. In a shell without an editor use `git -c core.editor=true rebase --continue`.
9. The way out at any time is `git merge --abort`, `git rebase --abort` or `git cherry-pick --abort`, which returns to the state before the operation.

- Do not hand-merge lockfiles and generated files. Take one side and regenerate with the package manager or generator.
- A rebase stops once per conflicting commit. Repeat the steps each time.
- `git rebase --skip` drops the commit being replayed. Use it only when that commit is empty or already upstream.

## Stash

```sh
git stash push -u -m "wip parser"      # -u includes untracked files
git stash list
git stash show -p "stash@{0}"
git stash apply "stash@{0}"            # keeps the stash (pop = apply + drop)
git stash branch <new-branch> "stash@{0}"   # when apply conflicts with later changes
```

Prefer `apply`, verify, then drop. If `pop` hits a conflict the stash is kept, so resolve first and drop afterwards. A dropped stash can sometimes be found with `git fsck --unreachable --no-reflogs` (look at the commit entries with `git show <sha>`).

## Bisect

```sh
git bisect start
git bisect bad                 # the current commit is broken
git bisect good v1.4.0         # a commit known to work
git bisect run <command>       # exit 0 = good, 125 = skip, 1 to 127 otherwise = bad
git bisect log
git bisect reset               # always, when done
```

- Needs a clean working tree and a deterministic test command. Try the command by hand on the good and on the bad commit first.
- If a commit cannot be built, the script should exit 125 so it is skipped.
- The result line reads `<sha> is the first bad commit`. Show it with `git show --stat <sha>`.

## Other rescues

- Detached HEAD with new commits: `git switch -c <name>` before switching away.
- Deleted branch: find the tip in `git reflog`, then `git branch <name> <sha>`.
- Bad commit already pushed: revert and push. Do not force-push shared branches. If a force-push is truly required and approved, use `git push --force-with-lease`.
- Pushed secret: rotate the secret first. Rewriting history is secondary and is the user's decision.
- Remote is ahead: `git pull --rebase`, or `git fetch` and merge. Never force over it.

## After recovery

Run `git status` and `git log --oneline --graph -15`, then build and test. Tell the user what changed and where any backup branch or stash is.

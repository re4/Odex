---
name: review-checklist
description: Procedure and checklist for reviewing a code change by reading the whole diff with its surrounding code, checking correctness, error handling, concurrency, API compatibility, tests and readability, and reporting findings by severity with file and line. Use when asked to review a diff, branch, pull request, commit or file for bugs and quality.
---

# Code review checklist

A review finds real defects. The output is a list of findings, each precise enough for the author to reproduce and fix. Do not edit files during a review unless asked.

## 1. Get the change

```sh
git status --short
git diff                       # unstaged
git diff --staged              # staged
git diff <base>...HEAD         # branch against its merge base
git diff --stat <base>...HEAD
git log --oneline <base>..HEAD
```

- Read the entire diff, every hunk. Do not review from the stat or from commit messages.
- Untracked new files are part of the change. `git status` lists them, so read them too.
- Learn the intent from commit messages, the PR description, the linked issue and the user's request. Review against that intent.

## 2. Read around the diff

The diff shows what changed, not what it broke. For each changed function:

- Read the whole function and the code near it, not only the hunk.
- Search for callers of every changed signature or behavior. Are all call sites updated?
- Look for other implementations of the same interface and for copies of the changed logic. Was only one copy fixed?
- Read the tests that cover it. Do they still assert the right thing?
- Check configuration, schemas, migrations and docs that mention the changed names.

## 3. What to check, in this order

1. Correctness
   - Does it do what was intended for normal input?
   - Boundaries such as empty, zero, one, maximum, negative, null or undefined, very long, unicode, duplicates.
   - Off-by-one, inverted condition, wrong operator, wrong variable after copy and paste, integer overflow or truncation, float equality, time zones.
   - State problems such as order of operations, partial updates when a step fails, stale caches, mutation of shared data or of arguments.
   - Removed code. Was any behavior dropped by accident?
2. Error handling
   - Every fallible call is handled or propagated. No swallowed exceptions, ignored return values or floating promises.
   - Cleanup happens on every path (files, locks, transactions, temporary files).
   - Error messages are useful and contain no secrets. Retries are bounded.
3. Concurrency
   - Shared mutable state without synchronization, check-then-act races, lock ordering, blocking while holding a lock.
   - Async code with a missing `await`, unhandled rejection, parallel writes, cancellation or re-entrancy problems.
4. API and compatibility
   - Public signatures, wire formats, database schema, config keys, CLI flags and file formats. Is anything broken, is there a migration, can old data still be read?
   - Changed defaults, and behavior while old and new versions run side by side.
5. Security. Untrusted input reaching queries, shell commands, file paths or templates, missing authorization on new endpoints, secrets in code or logs. Use the security-review skill for depth.
6. Performance, only where it matters. Work inside loops (N+1 queries), unbounded growth, blocking calls on hot or UI paths, accidental quadratic behavior.
7. Tests
   - Is the new behavior or the fixed bug covered? Would the test fail without the change?
   - Do tests assert outcomes, not only that nothing throws? Were tests weakened or deleted to pass?
8. Readability. Misleading names, dead code, duplicated logic, comments that contradict the code, undocumented public API.

## 4. Verify before reporting

- For each suspected bug, trace the path. Which input, through which lines, gives which wrong result? If you cannot build the scenario, investigate further or file it as a question.
- Make sure the problem is introduced or touched by this change. Older problems go in a separate short section.
- Confirm cheaply where possible by running the existing tests, the type checker or a small script. Do not run anything destructive or anything that needs network or credentials.
- Line numbers must point at the file as it is after the change.

## 5. Severity

| Level | Meaning |
| --- | --- |
| Critical | data loss, security hole, crash or wrong result on a common path |
| High | bug on a realistic path, breaking change without migration |
| Medium | edge-case bug, missing error handling, no test for risky logic |
| Low | maintainability problem with a concrete cost |
| Question | intent is unclear and the author must answer |

## 6. Report format

Order findings by severity. One finding looks like this.

```text
[High] src/cart/total.ts:48 - Discount applied twice for bundled items
Scenario: the cart holds a bundle and a coupon. applyCoupon() runs at line 48 and again through recalc() at line 71.
Result: the total is 10% lower than it should be.
Fix: remove the call at line 48, or make recalc() start from the stored pre-discount subtotal.
```

- Each finding has `path:line`, a title that names the defect, a concrete scenario (input and steps), the wrong result and a concrete fix.
- One finding per defect. Repeated instances go under one finding with all their locations.
- End with a short verdict (safe to merge, merge after fixes, or needs rework) and say what you did not review or could not verify.

## Do not

- No style nitpicks that a formatter or linter covers (whitespace, quotes, import order). Mention style only when it hides a bug.
- No vague advice such as "consider adding error handling" without a failing scenario.
- No invented findings. If the change is correct, say "No defects found", state what you checked, and stop.
- No praise sections and no summary of what the diff does.
- No redesign by personal preference. Raise design only when it causes a defect or a concrete cost.

---
description: Review the working tree or branch diff and list findings without changing files
argument-hint: [base ref or path filter]
---
Review the current changes for defects. Optional base ref or path filter from the user: $ARGUMENTS

1. Decide what to review. If the input names a ref (branch, tag or commit), review `git diff <ref>...HEAD` plus uncommitted changes. If it names a path or glob, restrict the diff to it. If it is empty, review staged and unstaged changes plus untracked files, and when the tree is clean, review the branch against the default branch.
2. State in one line what is being reviewed and how many files and lines it covers.
3. Read the whole diff. For every changed function read the surrounding code, its callers and its tests.
4. Follow the review-checklist skill: correctness first, then error handling, concurrency, API and compatibility, security, tests, readability.
5. Build the concrete failure scenario for each suspected defect before reporting it. Drop what you cannot support, and list unclear intent as a question.
6. Where it is cheap and safe, run the project's type check or the tests for the touched code to confirm.

Do not modify, stage or commit any file.

Report findings ordered by severity, each with `path:line`, the scenario, the wrong result and a concrete fix. Skip style points that a linter or formatter handles. Keep older, unrelated problems in a separate short list. If there are no defects, say so and state what was checked. End with a verdict and anything left unreviewed.

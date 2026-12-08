---
description: Run the tests and fix failures at the root cause without weakening tests
argument-hint: [test command or filter]
---
Run the test suite and fix the failures. Test command or filter from the user (if empty, find the project's standard test command in its config, scripts or CI files): $ARGUMENTS

1. Run the tests and capture the full output. If the suite cannot start (missing dependency, build error), fix or report that first.
2. List every failing test with its error. Group failures that share one cause.
3. For each group, read the test and the code it exercises, then decide which is wrong.
   - The code has a bug. Fix the code.
   - The test is outdated because behavior was changed on purpose (check commits, docs and the user's request). Update the test to the new intended behavior and say so.
   - The test is flaky. Follow the flaky-tests skill.
   - The environment is broken (missing service, wrong version). Report it and do not paper over it.
4. Never make a test pass by deleting it, skipping it, loosening or removing assertions, adding retries or sleeps, catching the error, or special-casing test mode in production code. Do not update snapshots without checking that every difference is intended.
5. Make the smallest fix, run the affected tests again, then run the whole suite to catch regressions.
6. Stop after three failed attempts on the same failure and report what you learned.

Report the command used, the failures found, root cause and fix for each (file and line), the final pass and fail counts, and anything still failing with your best diagnosis.

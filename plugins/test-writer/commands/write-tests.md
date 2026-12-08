---
description: Write tests for a file, function or feature and run them
argument-hint: <file, function or feature>
---
Write automated tests for: $ARGUMENTS

1. If the target is missing or ambiguous, ask which file or behavior is meant and stop.
2. Find the project's test framework, test command and conventions. Read two or three existing tests near the target and follow their layout, naming, fixtures and mocking style. Do not add new test dependencies.
3. Read the code under test and its callers. List the behaviors to cover: main paths, boundaries, error paths, and any bug the user mentioned.
4. Run the existing tests for that area first to confirm the starting state.
5. Write the tests following the writing-tests skill: behavior through the public interface, arrange, act, assert, one behavior per test, literal expected values, no sleeps, no real network, fixed time and randomness, temporary directories for files.
6. Run the new tests, then the surrounding suite.
7. Prove that each new test can fail. Break the code or the expectation briefly, see the failure, then restore. Leave nothing temporary behind.
8. If a test exposes a real bug in the code, keep the test, do not change production code unless asked, and report the bug with the failing output.

Report the test files added or changed, the behaviors covered, the command used and its result, bugs found, and behaviors left untested with the reason.

---
description: List untested behavior worth testing, most valuable first, without writing code
argument-hint: [path]
---
Find the most valuable missing tests. Path to analyze (if empty, use the whole project, starting with central and recently changed code): $ARGUMENTS

This is analysis only. Do not write or change any code or tests.

1. Find the test framework and where the tests live. Map source files to the tests that exercise them.
2. If a coverage tool is already configured and cheap to run (`pytest --cov`, `vitest run --coverage`, `jest --coverage`, `cargo llvm-cov`, `go test -cover ./...`), run it and use the numbers as a hint. Do not install tools. Line coverage alone does not prove that behavior is tested.
3. Read the public functions, handlers and commands in scope. For each, list its behaviors: main paths, boundaries, error paths, state changes.
4. Check which behaviors have a test with a real assertion. Note tests that execute code without asserting on the result.
5. Rank the gaps by value, meaning the likelihood of a bug times the cost of that bug. Prefer logic around money, data, permissions and parsing, complex branching, recently changed code and places where bugs occurred before over trivial code.

Report a ranked list of at most 15 gaps. For each give `path:line` of the code, the untested behavior as "given, when, then", why it matters, and the kind of test needed (unit, integration or property). Then name the areas that are well covered and anything you could not assess.

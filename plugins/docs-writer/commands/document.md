---
description: Add or fix doc comments for a file, symbol or folder without changing behavior
argument-hint: <file, symbol or folder>
---
Add or fix documentation comments for: $ARGUMENTS

1. If no target was given or it cannot be found, ask and stop. For a folder, list the files first and work through the public API. Skip generated and vendored code.
2. Read the target code completely, plus its callers and tests, so that the docs describe real behavior: defaults, validation, errors, side effects.
3. Identify the doc comment style used in this project and language (docstring style, JSDoc or TSDoc, rustdoc, godoc) and follow it.
4. Document each public item following the api-docs skill: summary line, parameters, return value, errors, side effects, and a short example where it helps. Fix existing comments that are wrong or outdated, and remove comments that only repeat the code.
5. Change comments and docs only. No changes to behavior, signatures, names, imports or code formatting.
6. Verify. Run the formatter or linter check, and the build or doc tests if the project has them (for example `cargo test --doc`, `python -m doctest`, `tsc --noEmit`, `go vet`). Make sure every example compiles or runs.
7. Review your own diff and confirm that only comment lines changed.

Report the items documented, the comments corrected, how the examples were verified, and questions where the intended behavior was unclear or looked like a bug.

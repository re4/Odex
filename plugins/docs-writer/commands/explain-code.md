---
description: Explain how a file or symbol works with file and line references, no edits
argument-hint: <file or symbol>
---
Explain how this code works: $ARGUMENTS

Do not edit any file.

1. Locate the target. For a symbol, search for its definition. If several match, list them and ask which one is meant. If nothing was given, ask and stop.
2. Read the definition completely. Then read what it calls and what calls it, as far as needed to explain it, and the tests that show the intended use.
3. Trace the main flow with real data: what comes in, what happens step by step, what goes out. Follow the code, not the names, and check what helper functions really do before describing them.
4. Note the parts that are not obvious: invariants, error handling, concurrency, caching, side effects, configuration that changes behavior, and known limits.

Answer in this shape:

- Purpose in one or two sentences.
- Where it sits: callers and dependencies, with `path:line` references.
- Walkthrough of the main flow, each step with a `path:line` reference.
- Edge cases, errors and side effects.
- Anything that looks like a bug or a surprise, marked clearly as an observation.
- Open questions that the code did not answer.

Cite only lines you have read in this session and never guess line numbers. Match the depth to the size of the target and stay concise.

---
description: Explain one function in the open IDA database, then rename and document it
argument-hint: <function name or address>
---
Explain what this function does, using the open IDA database: $ARGUMENTS

1. List the IDA MCP tools and confirm which database is open (file and architecture). If none is open or the function cannot be found, say so and stop.
2. Decompile the function. Read the disassembly as well wherever the pseudocode looks wrong.
3. List its callers and callees. Decompile small unnamed callees first when the function depends on them, going at most two levels down.
4. Check the strings, constants and globals it references, and how callers use its return value.
5. Decide the purpose. Compare against known patterns (libc inlines, CRC, base64, RC4, TEA, parsers, dispatchers) before describing it as custom.
6. Write back to the database only what the evidence supports: function name, prototype, argument and local names, types, and a function comment with purpose, arguments, return value and evidence. Use a `maybe_` prefix when unsure. Do not patch bytes.
7. Append the result to the notes file `re-notes.md` (address, name, confidence, evidence).

Report a one-paragraph explanation, inputs and outputs, side effects, notable callers and callees with addresses, what was renamed or retyped, the confidence (confirmed, likely or guess) and open questions.

Do not run the binary. If the function is a licence or DRM check, explain it at a high level and give no bypass steps.

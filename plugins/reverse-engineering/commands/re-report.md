---
description: Write a reverse engineering report from the analysis notes so far
argument-hint: [output path]
---
Write a reverse engineering report from the work done so far. Output path from the user (if empty, write `re-report.md` next to the notes file): $ARGUMENTS

1. Gather the material: the notes file (`re-notes.md` or the one used in this session), the triage output and, if the IDA MCP tools are available, the renamed functions and comments in the open database.
2. If there are no notes and no analysis in this session, say so and stop. Do not invent findings.
3. Follow the re-report skill: Summary, Scope, Method, Findings, Indicators, Open questions, Appendix.
4. Every finding needs an address, evidence and a confidence level. Check again in the database any claim whose evidence is missing, and move what cannot be verified to Open questions.
5. Include the sample SHA-256 and the image base that the addresses refer to. Defang URLs, domains and IP addresses.
6. Leave out bypass instructions, patch bytes, key generators and runnable malicious code.
7. If the output file already exists, ask before overwriting it.

After writing, print the path, the number of findings per confidence level, and the open questions.

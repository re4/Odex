---
name: re-report
description: Structure and rules for a reverse engineering write-up with summary, scope, method, findings backed by addresses and evidence, indicators and open questions. Use when the user asks for a report, write-up or documentation of a binary analysis, CTF solution, protocol or file format study, or vulnerability finding.
---

# Reverse engineering report

Write for a reader who has not seen the binary and must be able to check every claim.

## Before writing

- Collect the notes file, the renamed functions and comments in the database, the triage output and any scripts written during the analysis.
- Drop everything that has no evidence. Unverified ideas go under Open questions.
- Identify the reader. An incident responder wants behavior and indicators. A developer wants root cause and fix. A CTF reader wants the path to the solution. An interoperability engineer wants formats and protocols.

## Structure

```markdown
# <Subject> - <conclusion in one line>

## Summary
3 to 6 sentences. What the file is, what it does, the most important finding, overall confidence.

## Scope
- Sample (name, size, SHA-256, file type, architecture)
- The question that was asked, and what was out of scope
- Context and authorization (CTF challenge, own product, incident sample, interoperability work)
- Limits (static only, packed sections not analyzed, time spent)

## Method
Tools with versions, static or dynamic, environment, image base used for all addresses.

## Findings
### F1. <the claim in one sentence>
- Confidence (confirmed, likely or guess)
- Location (0x140001230 `decrypt_config`, called from 0x140001890)
- Evidence (short pseudocode or disassembly excerpt, string, xref)
- Meaning (why it matters)

## Indicators
Table with type, value (defanged), where found (address), context.

## Open questions
What is unknown and what would answer it.

## Appendix
Function table (address, name, purpose), struct definitions, decoder scripts, long string lists.
```

## Rules for findings

- One claim per finding. State the claim first, then the evidence.
- Every address in hex with `0x`, together with the function name. State the image base once, or give RVAs, because addresses shift under ASLR.
- Quote only what is needed, 5 to 15 lines of cleaned-up pseudocode with a comment on the key line.
- Separate observation from inference. "Calls `VirtualAlloc` with PAGE_EXECUTE_READWRITE at 0x1400015F2" is an observation. "Likely unpacks a second stage" is an inference.
- Use fixed confidence words.
  - confirmed means traced in the code or reproduced with a script
  - likely means consistent evidence that was not fully traced
  - guess means a hint from a name or string only
- Make numbers reproducible. Write out key bytes, offsets, sizes and constants.
- Use the same names as the database so the reader can search for them.

## Content limits

- Vulnerability findings give the affected function and versions, root cause, the input and conditions that reach it, impact and a suggested fix. Include a proof-of-concept input only for software the user is authorized to test, and keep it minimal (a trigger or crash, no weaponized payload).
- Protection or licence logic is described at the level the stated purpose needs (interoperability, audit of the user's own product). No step-by-step bypass, patch bytes or key generators.
- Malware reports describe behavior, indicators and detection ideas. No rebuilt or improved versions of the malicious code.

## Indicators

- Defang network indicators, for example `hxxp://bad[.]example/path` and `10.0.0[.]1`.
- Useful types are sha256, domain, ip, url, file path, registry key, mutex, service name, named pipe and user agent.
- Say whether each indicator is hardcoded, decoded from configuration (point to the decoder finding) or derived.
- Library strings and compiler artifacts are not indicators.
- A detection rule can be added when strings or byte patterns are specific enough.

```text
rule Sample_Config_Decoder {
    strings:
        $path = "gate.php" ascii
        $key  = { 4B 3A 91 0C ?? ?? 77 21 }
    condition:
        uint16(0) == 0x5A4D and all of them
}
```

## Style

- Present tense for what the code does, past tense for what the analyst did.
- No speculation in the Summary and nothing there that is missing from the Findings.
- Tables for function lists and indicators, code blocks for code, raw tool output only in the Appendix.
- Short sentences. No filler and no narrative of dead ends unless a dead end rules something out.

## Final check

- [ ] file identity and hash present
- [ ] every finding has an address, evidence and a confidence level
- [ ] the summary matches the findings
- [ ] indicators are defanged
- [ ] limits and open questions are stated
- [ ] no bypass instructions and no runnable malicious code

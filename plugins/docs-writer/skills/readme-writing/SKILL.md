---
name: readme-writing
description: How to write or refresh a project README in the order a reader needs it, with what the project is, install, a quick start that really runs, configuration, common tasks and troubleshooting, and every command verified. Use when creating, rewriting or updating README.md or a getting started guide.
---

# README writing

A README answers, in this order: what is this, can I use it, how do I get it running, how do I do the common things, and what do I do when it breaks.

## 1. Gather facts from the project, not from memory

- Manifests and build files (`package.json`, `pyproject.toml`, `Cargo.toml`, `go.mod`, `*.csproj`, `Makefile`, `Dockerfile`, `docker-compose.yml`) give the name, version, scripts, entry points and required runtime versions.
- Entry points such as `main`, CLI definitions, exported modules and server start code.
- Configuration, found by searching for environment reads (`process.env`, `os.environ`, `std::env::var`), config file loaders, CLI flags and the defaults in code.
- CI workflow files show the real install, build and test commands.
- Existing docs, the `docs/` folder, examples, `LICENSE`, `CONTRIBUTING.md`.
- The existing README. Keep what is correct and keep the project's voice.

What cannot be found in the project is asked about or left out. Never invent features, flags, URLs, package names or version numbers.

## 2. Structure

```markdown
# Project name

One or two sentences on what it does and for whom. Optionally 3 to 5 bullets with the key capabilities.

## Requirements
Operating systems, runtime versions, system packages, accounts or hardware.

## Install
Copy-paste commands, one block per supported method.

## Quick start
The shortest path to a visible result, with commands and the expected output.

## Configuration
A table with option or environment variable, default and meaning. Where the config file lives. A minimal example.

## Usage
Common tasks, each with a heading, a command or code example, and the result.

## Troubleshooting
Symptom, cause and fix for problems users really hit.

## Development
Build from source, run the tests, project layout in a few lines.

## License
```

- Small project: drop sections that would be empty. Large project: keep the README short and link into `docs/`.
- For a library the quick start is a minimal code example that compiles. For a CLI it is one real command with its output. For a service it is how to start it plus one request against it.

## 3. Verify every command

- Run each command in the README when that is safe, such as build, test, `--help`, `--version` and a local quick start. Use a clean state where possible (fresh clone or temporary directory) so hidden prerequisites show up.
- Paste real output, trimmed. Never write output from imagination.
- Do not run commands that install system-wide, need credentials, cost money, deploy, delete data or touch a user's real installation. Check those against scripts and CI files, and list them as not verified in your report to the user, not in the README.
- Search the repository for every file path, script name and flag you mention to confirm that it exists.
- Relative links must resolve to files. Do not add external URLs that you cannot confirm from the project.
- Compile or run code examples. Keep their imports so they can be pasted as they are.

## 4. Writing rules

- Lead with what the reader does, not with history or philosophy.
- Commands go in fenced blocks with a language tag (`sh`, `powershell`, `toml`), one command per line, without a `$` prompt so that copying works.
- Say which platform a command is for when Windows differs from Linux and macOS.
- Placeholders are obvious and explained (`<your-api-key>`). Never show a real-looking secret.
- Short sentences, present tense, direct address ("Run", "Set"). Define project-specific terms once.
- Tables for options, numbered lists for ordered steps, bullets for the rest.
- State what is not supported and what is known to be broken.
- No badge walls, no emojis, no marketing words ("blazing fast", "simply", "just"), no table of contents in a short file, and no Roadmap, Acknowledgements or "star this repo" sections unless requested.
- Describe the current state. Version history belongs in the changelog.

## 5. Refreshing an existing README

- Compare the text with reality: commands, flags, config keys, versions, paths, screenshots. Fix what is wrong, delete what no longer exists, add what is missing.
- Keep structure and tone unless a rewrite was requested. A small diff beats a full rewrite.
- Do not remove a section only because you cannot verify it. Flag it to the user.

## Final check

- [ ] the first screen says what it is and how to install it
- [ ] the quick start was run end to end and the output matches
- [ ] every config key and flag exists in the code with the stated default
- [ ] no invented links, names or numbers
- [ ] the user is told which commands were run and which were not

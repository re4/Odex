---
description: Write or refresh README.md from the actual project
argument-hint: [focus]
---
Write or refresh the project's `README.md`. Focus requested by the user (if empty, cover the whole README): $ARGUMENTS

1. Read the existing README if there is one, the manifest and build files, entry points, the code that loads configuration, CI workflows, examples and the `docs` folder.
2. Follow the readme-writing skill. The order is what it is, requirements, install, quick start, configuration, usage for common tasks, troubleshooting, development, license. Leave out sections with nothing real to say.
3. Take every name, command, flag, default and version from the project files. Do not invent features, links, badges or numbers.
4. Verify commands by running them when that is safe (build, tests, help output, a local quick start). Do not run installers, deployments, or anything that needs credentials, costs money, deletes data or touches a real installation. Check those against scripts and CI files.
5. If a README exists, keep its correct content and tone, fix what is wrong, remove what no longer exists and add what is missing. Prefer a focused diff over a rewrite unless the user asked for one.
6. Check that every relative link and every file path mentioned exists.

Report the sections added, changed and removed, which commands were run and with what result, which were not verified and why, and facts you could not find in the project.

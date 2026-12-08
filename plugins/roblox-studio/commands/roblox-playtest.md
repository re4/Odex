---
description: Play-test the open place, fix script errors and repeat until the output is clean
argument-hint: [what to test]
---
Play-test the Roblox place that is open in Studio and fix what breaks. Extra focus from the user (may be empty): $ARGUMENTS

1. List the Studio MCP tools, confirm that Studio is open and which place is loaded. If Studio is not reachable, stop and tell the user what to open.
2. If the project folder has `default.project.json`, fixes go into the files on disk. Otherwise edit scripts through Studio.
3. Start a play test, wait for scripts to start, then read the console output from both server and client.
4. Stop the play test. List every error and warning that comes from the project's own scripts, with script path and line.
5. Fix the first error at its root cause. Read the script first, make the smallest edit, and do not delete instances or hide errors behind `pcall`.
6. Start the play test again and repeat steps 3 to 5 until a run has no errors from project scripts, or the same error survives 5 attempts.
7. If the user named a feature above, exercise it during the test (with input tools if they are available, otherwise ask the user to perform the action) and check the output.

Report the errors found, the fix for each (script path and what changed), the result of the last run, and anything not verified, such as DataStore calls blocked in Studio.

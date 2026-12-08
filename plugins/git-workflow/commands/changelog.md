---
description: Group commits into Added, Changed and Fixed and write or update CHANGELOG.md
argument-hint: [range or tag such as v1.2.0..HEAD]
---
Update the changelog for this commit range or tag: $ARGUMENTS

1. Resolve the range. A single tag or ref means from that ref to `HEAD`. If nothing was given, use the latest tag from `git describe --tags --abbrev=0` up to `HEAD`. If there are no tags, ask.
2. Read `git log --no-merges --format="%h %s%n%b" <range>`. For commits with unclear subjects, read the diff.
3. Read the existing `CHANGELOG.md` and keep its format, heading style and language. If there is none, create it in Keep a Changelog format with an `Unreleased` section.
4. Group the entries under Added, Changed, Deprecated, Removed, Fixed and Security, leaving out empty groups. Put breaking changes first and mark them.
5. Write each entry for users of the project, describing what changed for them. Combine commits that belong to one change. Leave out refactors, test-only, CI and formatting commits unless users are affected.
6. Keep issue and PR references that appear in the commits, such as `(#123)`. Do not invent references, dates or version numbers. Put the entries under `Unreleased` unless the user named a version.
7. Insert the new section above older releases. Do not rewrite existing entries.

Do not commit. Report the range used, the number of commits read and skipped, and the entries added.

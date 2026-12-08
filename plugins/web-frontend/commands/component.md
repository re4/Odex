---
description: Build a UI component that follows the project's existing patterns
argument-hint: <Name> <what it should do>
---
Build this UI component: $ARGUMENTS

If the name or the behavior is unclear, ask one short question before writing code.

1. Study the project first: framework and version, TypeScript settings, styling system, design tokens, component folder layout, naming and export conventions, test and story setup. Read two or three existing components of a similar kind and copy their patterns. Reuse existing primitives (buttons, inputs, icons) instead of creating new ones.
2. Check that a component with this purpose does not exist already. If it does, propose extending it.
3. Design the API before coding: typed props with the smallest useful set, literal unions for variants, native element props passed through, `children` or slots where composition fits.
4. Implement it following the react-typescript skill, or the equivalent rules of the project's framework: pure render, local state only where needed, derived values computed in render, effects only for synchronization and with cleanup.
5. Cover the states that apply: default, hover and focus, active, disabled, loading, empty, error, long content, narrow width, dark theme.
6. Make it accessible: semantic element, accessible name, keyboard operation, visible focus, correct ARIA states.
7. Style it with the project's system and tokens. No hardcoded colors and no one-off spacing values.
8. Add what similar components have (test, story or example file) and a short usage example in any case.
9. Run the type check, linter and tests, and fix what you introduced.

Report the files created, the props API, a usage example, the states covered, the checks run with their results, and the assumptions you made.

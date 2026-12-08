---
description: Audit a component, page or path for accessibility issues, listed by severity with fixes
argument-hint: <component, page or path>
---
Audit the accessibility of: $ARGUMENTS

Do not edit files unless the text above asks for fixes. If no target was given, ask which component or page to audit and stop.

1. Find the source of the target: markup or JSX, styles, and the components it renders. Read them completely, including shared components such as buttons, inputs, dialogs and icons.
2. Check against the web-accessibility skill at WCAG 2.2 level AA.
   - Semantics: native elements, heading order, landmarks, lists, tables.
   - Names: a label for every form control, names for icon buttons, alt text, link text.
   - Keyboard: every action reachable and operable, logical order, visible focus, no traps, Escape closes overlays.
   - Focus management: dialogs, menus, route changes, content that is added or removed.
   - ARIA: valid roles, states kept in sync, nothing redundant or contradicting native semantics, live regions for async updates.
   - Visual: contrast of text, icons and focus rings in every theme, no meaning by color alone, zoom and reflow, reduced motion.
3. If the project has accessibility linting or tests (eslint-plugin-jsx-a11y, axe), run them for the target. If the app is running and a browser tool is available, inspect the accessibility tree and tab through the flow. Otherwise say that the audit is based on source code only.
4. Confirm each issue in the code before listing it. Do not list guesses.

Report the issues grouped as critical, serious, moderate and minor. For each give `path:line`, who is affected and how, the WCAG success criterion if known, and the concrete fix as a short code change. Finish with what passed and what could not be checked without a screen reader or a running app.

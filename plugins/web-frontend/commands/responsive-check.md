---
description: Find and fix layout breakage at narrow and wide widths
argument-hint: <page or component>
---
Check the responsive behavior of this page or component and fix what breaks: $ARGUMENTS

If no target was given, ask which page or component to check and stop.

1. Find the markup and styles of the target and of the layout containers around it. Note the styling system, breakpoints and spacing tokens the project uses.
2. If the app can run locally and a browser tool is available, view the target at 320, 375, 768, 1024, 1440 and 1920 CSS pixels wide and at 200% zoom. Otherwise review the CSS by reasoning about each width, and say that it was not checked visually.
3. Look for horizontal scrolling, clipped or overlapping text, content wider than its container, fixed widths and heights, flex and grid children that cannot shrink, long words and URLs, images without `max-width`, misuse of `100vw` and `100vh`, touch targets under 24 pixels, overlong lines of text on wide screens, and tables or code blocks without a scroll container.
4. Test with hard content: long labels, the empty state, a single item, many items.
5. Fix each problem at its cause following the css-layout skill: intrinsic sizing, `minmax(0, 1fr)`, `min-width: 0`, wrapping, `gap`, container queries or content-based breakpoints. Do not add `overflow-x: hidden` to hide a symptom, and do not add magic numbers or device-specific hacks.
6. Keep the changes small and inside the project's styling conventions. Do not redesign.
7. Check every width again after the changes, in both color schemes if the project has them, and run the linter or style check.

Report each problem with the width where it appeared and `path:line`, the fix applied, what was verified visually and what only by reading the code, and remaining issues that need a design decision.

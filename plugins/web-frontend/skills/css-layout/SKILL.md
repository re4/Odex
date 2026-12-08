---
name: css-layout
description: CSS layout rules covering when to use flexbox or grid, responsive design without magic numbers, container queries, spacing scales with custom properties, preventing overflow bugs, and dark mode with color-scheme and variables. Use when building or fixing page and component layout, responsive behavior, spacing, overflow or theming in CSS.
---

# CSS layout

First check how the project styles things (plain CSS, CSS Modules, Tailwind, CSS-in-JS, a design token file) and use that system and its tokens. The rules below apply in any of them.

## Flexbox or grid

- Flex for one dimension where content decides the sizes. Toolbars, navigation rows, button groups, a label next to an input, pushing one item to the end.
- Grid for two dimensions, or where the container decides the sizes. Page shells, card galleries, forms with aligned columns, items in different rows that must line up, overlapping items in one cell.
- Neither for stacked text content. Normal block flow is enough.
- Space items with `gap` in both, not with margins on the children.

```css
/* Card grid that adapts without a media query */
.cards { display: grid; gap: var(--space-4); grid-template-columns: repeat(auto-fill, minmax(min(16rem, 100%), 1fr)); }

/* Page shell, one column first, sidebar when there is room */
.shell { display: grid; gap: var(--space-6); grid-template-columns: minmax(0, 1fr); }
@media (min-width: 48rem) { .shell { grid-template-columns: minmax(12rem, 18rem) minmax(0, 1fr); } }

/* Row that wraps, with the last group pushed to the end */
.toolbar { display: flex; flex-wrap: wrap; align-items: center; gap: var(--space-2); }
.toolbar > .end { margin-inline-start: auto; }
```

- `auto-fill` keeps empty tracks, `auto-fit` collapses them so the items stretch.
- Center with `display: grid; place-items: center;`.
- `flex: 1` gives equal shares, `flex: none` keeps fixed items such as icons from shrinking.
- Use `aspect-ratio` for media boxes.

## Responsive without magic numbers

- Mobile first. Base styles serve narrow screens and `min-width` queries add complexity.
- Let the content set breakpoints. Add one where the layout breaks, not at device names. Use the project's breakpoint tokens, in `rem` or `em`.
- Prefer intrinsic sizing. `max-width: 65ch` for prose, `width: min(100% - 2rem, 72rem); margin-inline: auto;` for page containers, plus `minmax()`, `fit-content` and `clamp()`.
- Fluid type has bounds and a `rem` part so that zoom works, as in `font-size: clamp(1rem, 0.9rem + 0.5vw, 1.25rem);`.
- No fixed heights on containers with text (use `min-height`) and no fixed pixel widths on things that hold content.
- Units: `rem` for type and spacing, `%` and `fr` for shares, `ch` for line length, `dvh` or `svh` instead of `100vh` on mobile, `px` only for borders and hairlines.
- Logical properties (`margin-inline`, `padding-block`, `inset-inline-start`) keep right-to-left layouts working.
- Media: `img, video, svg { max-width: 100%; height: auto; }` plus `width` and `height` attributes to prevent layout shift.
- A magic number is a value that only works for the current content (`top: 37px`, `width: calc(100% - 213px)`, `margin-top: -4px`). Replace it with layout (gap, alignment, grid tracks) or a named custom property.

## Container queries

Use them when a component must adapt to the space it gets (a card in a sidebar or in the main column), not to the viewport.

```css
.card-wrap { container-type: inline-size; container-name: card; }
.card { display: grid; gap: var(--space-3); }
@container card (min-width: 30rem) {
  .card { grid-template-columns: 10rem 1fr; }
}
```

- The container is an ancestor. An element cannot query itself, and the width of the container must not depend on its children.
- Media queries stay for page-level layout and for user preferences.

## Spacing and custom properties

```css
:root {
  --space-1: 0.25rem; --space-2: 0.5rem; --space-3: 0.75rem; --space-4: 1rem;
  --space-6: 1.5rem; --space-8: 2rem; --space-12: 3rem;
  --radius: 0.5rem;
}
```

- Use the scale for every margin, padding and gap. No one-off values such as `13px`. Use the project's scale if it has one.
- The parent owns the space between children (`gap`, or `.stack > * + * { margin-block-start: var(--space-4); }`). Components do not set outer margins on themselves.
- Component variables with fallbacks make variants cheap, as in `padding: var(--button-pad, var(--space-2) var(--space-4));`.
- Keep z-index values in a few named variables and create stacking contexts on purpose with `isolation: isolate`.

## Overflow bugs

Find the element that sticks out by running this in the browser console.

```js
for (const el of document.querySelectorAll("*")) {
  if (el.getBoundingClientRect().right > document.documentElement.clientWidth) console.log(el);
}
```

- A flex or grid child refuses to shrink (long word, `<pre>`, table, input) because its `min-width` is `auto`. Set `min-width: 0` on the flex child, and use `minmax(0, 1fr)` instead of `1fr` for grid tracks.
- Long unbroken strings (URLs, ids) need `overflow-wrap: anywhere`.
- Single-line truncation is `overflow: hidden; text-overflow: ellipsis; white-space: nowrap;` on an element with a constrained width.
- `width: 100%` plus padding overflows unless `box-sizing: border-box` is set globally.
- `100vw` includes the scrollbar and causes horizontal scrolling. Use `100%`.
- Do not hide the symptom with `overflow-x: hidden` on `body`. It can break `position: sticky` and hides real bugs. Fix the element, or use `overflow: clip` on the nearest suitable ancestor.
- Wide tables and code blocks go in a wrapper with `overflow-x: auto`.
- A scrolling area inside a flex or grid layout needs `min-height: 0` on that child, then `overflow: auto`.
- Sticky positioning fails when an ancestor has `overflow` set or when no `top` is given.

## Dark mode

```css
:root {
  color-scheme: light dark;                  /* form controls and scrollbars follow the theme */
  --bg: light-dark(#ffffff, #121214);
  --surface: light-dark(#f5f5f7, #1c1c20);
  --text: light-dark(#1a1a1a, #ececf0);
  --border: light-dark(#d0d0d7, #34343c);
  --accent: light-dark(#0b57d0, #8ab4f8);
}
:root[data-theme="light"] { color-scheme: light; }
:root[data-theme="dark"] { color-scheme: dark; }
body { background: var(--bg); color: var(--text); }
```

- `light-dark()` follows `color-scheme`. For older browsers define the light values on `:root` and override them inside `@media (prefers-color-scheme: dark)` and under `[data-theme="dark"]`.
- Components use semantic variables only (`--bg`, `--text`, `--border`), never raw hex values.
- The default follows the system. A manual toggle sets `data-theme` on `<html>` and is applied before first paint to avoid a flash.
- Dark is not inverted light. Use dark gray surfaces, lighter surfaces for elevation, less saturated accents, and check contrast again in both themes.
- Icons use `currentColor`. Add `<meta name="color-scheme" content="light dark">` so the first paint has the right background.

## Verify

- Check at 320, 768, 1280 and 1920 CSS pixels wide and at 200% zoom. No horizontal scrollbar, no clipped or overlapping text.
- Test with extreme content, such as very long words, long translated labels, an empty list, one item and a hundred items.
- Check both color schemes, and right-to-left if the project supports it.

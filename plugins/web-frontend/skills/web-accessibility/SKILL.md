---
name: web-accessibility
description: Accessibility rules for web interfaces covering semantic HTML, accessible names and labels, keyboard operability and focus management, minimal and correct ARIA, color contrast, reduced motion, and testing with the keyboard and the accessibility tree. Use when building or reviewing UI components, forms, dialogs, menus or pages, or when asked about a11y or WCAG.
---

# Web accessibility

Target WCAG 2.2 level AA unless the project states otherwise.

## 1. Semantic HTML first

The native element brings role, keyboard behavior and focus handling for free.

| Need | Use | Not |
| --- | --- | --- |
| Action on the page | `<button type="button">` | `<div onClick>` |
| Navigation to a URL | `<a href>` | a button or a clickable span |
| Text input and choices | `<input>`, `<select>`, `<textarea>`, radio buttons, checkboxes | custom div widgets |
| Modal dialog | `<dialog>` opened with `showModal()` | a positioned div |
| Show and hide | `<details>` with `<summary>`, or a button with `aria-expanded` | a clickable heading |
| Tabular data | `<table>` with `<caption>` and `<th scope>` | a grid of divs |
| Page regions | `<header>`, `<nav>`, `<main>`, `<aside>`, `<footer>` | divs only |

- One `<h1>` per page. Heading levels follow the structure without skipping, and are not chosen by font size.
- One `<main>`. Several `<nav>` regions each get an `aria-label`.
- Lists are `<ul>` or `<ol>`. Set `lang` on `<html>`. Every page or route has a meaningful `<title>`.
- Do not disable zoom (`user-scalable=no`, `maximum-scale=1`).

## 2. Names and labels

Every interactive element needs an accessible name. Every informative image needs a text alternative.

```html
<label for="email">Email</label>
<input id="email" name="email" type="email" autocomplete="email" required
       aria-describedby="email-hint email-error" aria-invalid="true">
<p id="email-hint">Used only for receipts.</p>
<p id="email-error">Enter an email address such as name@example.com.</p>

<button type="button" aria-label="Close dialog">
  <svg aria-hidden="true" focusable="false">...</svg>
</button>
```

- Every form control has a visible `<label>`. A placeholder is not a label.
- Group related controls with `<fieldset>` and `<legend>` (radio groups, address blocks).
- Icon-only buttons get an `aria-label` or visually hidden text, and the icon gets `aria-hidden="true"`.
- The accessible name contains the visible text, because voice control users say what they see.
- Informative images have an `alt` that conveys their meaning. Decorative images have `alt=""`. Never omit `alt`.
- Link text makes sense out of context ("Download invoice (PDF)", not "click here").
- Errors are text and not color alone, linked through `aria-describedby`. On submit, move focus to the first invalid field or to an error summary.
- Required fields have the `required` attribute and a visible indication.

## 3. Keyboard and focus

- Everything works with the keyboard alone. Tab and Shift+Tab move, Enter and Space activate, arrow keys move inside composite widgets (tabs, menus, radio groups, listboxes), Escape closes.
- Tab order follows the DOM order, which matches the visual order. Never use a positive `tabindex`. `tabindex="0"` adds an element to the order, `tabindex="-1"` makes it focusable by script only.
- Focus is always visible. Never remove the outline without a replacement.

```css
:focus-visible { outline: 2px solid var(--focus-ring); outline-offset: 2px; }
```

- Dialogs move focus inside on open, keep it inside while open, close on Escape and return focus to the trigger on close. A native `<dialog>` opened with `showModal()` handles most of this.
- When content is removed or the view changes, move focus to a logical place (the next item, the heading of the new view). Focus must never fall back to `<body>`.
- On client-side route changes, move focus to the new page heading or the main region and update `<title>`.
- Pages with long navigation start with a "Skip to main content" link.
- No keyboard traps and no actions triggered by focus alone. Content shown on hover also appears on focus and can be dismissed.
- Pointer targets are at least 24 by 24 CSS pixels (44 is better on touch screens). Drag actions have an alternative without dragging.

## 4. ARIA only when needed

- No ARIA is better than bad ARIA. If a native element does the job, use it.
- ARIA changes what is announced, never the behavior. A div with `role="button"` still needs `tabindex="0"` and Enter and Space handlers.
- Do not override native semantics (`<button role="link">`), do not put `aria-label` on a div or span without a role, and do not put `aria-hidden="true"` on anything focusable.
- Keep states in sync with the UI (`aria-expanded`, `aria-selected`, `aria-checked`, `aria-pressed`, `aria-current="page"`).
- Custom widgets implement the complete ARIA Authoring Practices pattern (roles, states, keys), or use a tested library that the project already has (Radix, React Aria, Headless UI).
- Announce dynamic updates with `role="status"` for non-urgent messages (saved, result count) and `role="alert"` for errors that need attention. The live region must exist in the DOM before its text changes.
- Mark a region that is updating with `aria-busy="true"`. Do not move focus to spinners.

## 5. Color, contrast and motion

- Contrast is at least 4.5 to 1 for text and 3 to 1 for large text (24px, or 18.66px bold), for icons, for control boundaries and for focus indicators. Check every theme, including hover states and placeholder text.
- Never convey meaning by color alone. Add text, an icon or a pattern (error states, chart series, required fields). Links inside text are underlined.
- Text can be zoomed to 200% and the page reflows at 320 CSS pixels wide without horizontal scrolling or clipping. Use `rem` for font sizes and no fixed heights on text containers.
- Respect the motion preference.

```css
@media (prefers-reduced-motion: reduce) {
  *, *::before, *::after {
    animation-duration: 0.01ms !important;
    animation-iteration-count: 1 !important;
    transition-duration: 0.01ms !important;
    scroll-behavior: auto !important;
  }
}
```

- Nothing flashes more than three times per second. Motion that starts on its own and lasts over 5 seconds has a pause control.

## 6. Testing

1. Keyboard pass. Tab through the whole flow without the mouse and check order, visible focus, activation, Escape, traps, and where focus lands after open, close and delete.
2. Accessibility tree. Inspect role, name and state of each interactive element in the browser devtools accessibility pane, or in a tree snapshot if a browser tool is available. A control without a name, or with the role `generic`, is a bug.
3. Automated checks. Run what the project has (`eslint-plugin-jsx-a11y`, `axe`, `jest-axe`, `@axe-core/playwright`, Lighthouse). They catch only part of the problems, so passing them is not proof.
4. Component tests query by role and name, as in `getByRole("button", { name: "Save" })`. If the query cannot find the element, assistive technology cannot either.
5. Zoom to 200%, narrow to 320 pixels, and switch on reduced motion and forced colors where possible.
6. Say what was not tested (a real screen reader, voice control).

## Severity for reports

- Critical: blocks a task for keyboard or screen reader users (unreachable control, keyboard trap, unlabeled form field, focus lost in a dialog).
- Serious: the task is possible but hard (errors not associated with fields, low contrast body text, wrong focus order).
- Moderate: confusing but workable (heading order, vague link text, missing landmark).
- Minor: polish.

Each finding gives the location, who is affected and how, the WCAG success criterion if known, and the concrete fix.

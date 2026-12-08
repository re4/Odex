---
name: react-typescript
description: React with TypeScript rules for component design, props typing, state placement, effects used only for synchronization, derived state, list keys, memoization only when measured, data fetching with loading and error states, and forms. Use when writing, reviewing or debugging React function components and hooks in .tsx files.
---

# React with TypeScript

First read two or three existing components and follow the project's conventions for file layout, styling, state and data libraries, naming and exports. Do not add a library for something the project already solves.

## Components

- One component, one job. Split when a component holds unrelated pieces of state, or when a part is reused or has its own loading and error handling.
- Never define a component inside another component's body. It is recreated on every render and loses its state.
- Rendering is pure. No mutation of props or outside variables, no side effects, no `Math.random()` or `Date.now()` in the output.
- Prefer composition. Accept `children` or slot props instead of a growing list of boolean flags.

## Props

```tsx
type ButtonProps = {
  variant?: "primary" | "secondary";
  loading?: boolean;
} & React.ComponentPropsWithoutRef<"button">;

export function Button({ variant = "primary", loading = false, disabled, children, ...rest }: ButtonProps) {
  return (
    <button {...rest} data-variant={variant} disabled={disabled || loading} aria-busy={loading}>
      {children}
    </button>
  );
}
```

- Type props with a `type` or `interface`. No `any`. `React.FC` is not needed. Children are `React.ReactNode`.
- Use string literal unions instead of plain `string`, and discriminated unions for props that exclude each other.

```tsx
type Props = { kind: "link"; href: string } | { kind: "button"; onClick: () => void };
```

- Wrappers extend the native element's props and spread the rest onto the element, so `aria-*`, `className` and handlers keep working.
- Event types are `React.ChangeEvent<HTMLInputElement>`, `React.FormEvent<HTMLFormElement>`, `React.MouseEvent<HTMLButtonElement>`.
- Callback props are named `onSomething`, the handlers `handleSomething`.

## State

- Keep state as local as possible. Lift it to the closest common parent only when siblings need it. Use context for values that many distant components read (theme, current user), not for values that change rapidly.
- Do not store what can be computed. Derive it during render.

```tsx
const visible = items.filter((item) => item.name.includes(query)); // no useState, no useEffect
```

- One source of truth. Do not copy props into state. To reset state when a prop changes, give the component a `key`.
- Update immutably, and use the updater form when the next value depends on the previous one, as in `setItems((prev) => [...prev, item])`.
- Replace contradictory booleans (`isLoading` plus `isError`) with one status union.

```tsx
type State<T> = { status: "loading" } | { status: "error"; error: Error } | { status: "success"; data: T };
```

- State that belongs in a link (filters, tabs, pagination) goes into the URL through the router. Server data lives in the data library's cache and is not duplicated in `useState`.

## Effects

Effects synchronize with something outside React, such as subscriptions, timers, DOM APIs, network or third-party widgets. Do not use an effect to

- derive data from props or state (compute it in render)
- react to a user action (do it in the event handler)
- reset state when a prop changes (use `key`)
- tell the parent about a state change (call the callback in the handler that sets the state)

Rules:

- The dependency array lists every reactive value the effect uses. Do not silence the `react-hooks/exhaustive-deps` rule. Restructure instead.
- Return a cleanup for every subscription, listener, timer and request. In development Strict Mode effects run twice, and the code must tolerate that.

```tsx
useEffect(() => {
  const controller = new AbortController();
  fetch(`/api/users/${id}`, { signal: controller.signal })
    .then((res) => (res.ok ? res.json() : Promise.reject(new Error(`HTTP ${res.status}`))))
    .then(setUser)
    .catch((err) => { if (err.name !== "AbortError") setError(err); });
  return () => controller.abort();
}, [id]);
```

## Data fetching

- Use the project's data layer when it has one (TanStack Query, SWR, RTK Query, framework loaders, server components). Write fetch-in-effect by hand only when there is none.
- Every async view handles loading, error (with a way to retry), empty and success. Never render only the happy path.
- Guard against stale responses by aborting or ignoring outdated requests. Check `response.ok`, because `fetch` does not reject on HTTP errors.
- Type the response at the boundary and validate untrusted data with the project's validator. Do not cast with `as`.
- For mutations, disable the submit control while pending, show the error, then invalidate or update the cache.

## Lists and keys

- `key` is a stable unique id from the data. Not the array index when items can be reordered, inserted or removed, and never a value generated during render.
- The key goes on the outermost element returned from `map`.

## Memoization

- The default is none. Add `useMemo`, `useCallback` or `React.memo` only after measuring a real problem with the React DevTools Profiler, or when a stable reference is required (effect dependency, memoized child).
- If the project uses the React Compiler, manual memoization is mostly unnecessary.
- Try cheaper fixes first, such as moving state down, passing `children`, splitting components or virtualizing long lists.

## Forms

- Every input has a `<label>`, a `name`, the right `type` and `autoComplete` (see the web-accessibility skill).
- Use a real `<form onSubmit>` with a `<button type="submit">` so that Enter works. Other buttons inside a form need `type="button"`.
- Controlled inputs (`value` plus `onChange`) when the UI reacts to each keystroke. Otherwise uncontrolled inputs read through `FormData` are simpler.

```tsx
function handleSubmit(event: React.FormEvent<HTMLFormElement>) {
  event.preventDefault();
  const values = Object.fromEntries(new FormData(event.currentTarget));
  // validate, then submit
}
```

- Validate on submit and on blur, not on every keystroke before the first submit. Show each error next to its field, linked with `aria-describedby`, and set `aria-invalid`.
- Use the project's form library (React Hook Form, Formik) when present.

## TypeScript hygiene

- No `any`, and no non-null `!` or `as` casts to silence errors. Narrow with checks.
- Write `useState<User | null>(null)` when the initial value does not show the type, and `useRef<HTMLDivElement>(null)` for DOM refs.
- Custom hooks start with `use` and return typed objects or `as const` tuples.
- Finish by running the project's type check (`tsc --noEmit`), linter and tests, and fix every new error.

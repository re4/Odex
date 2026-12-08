---
name: api-docs
description: How to document a public API with the code as the source of truth, covering purpose, parameters, return values, errors and a working example, with conventions for Python docstrings, JSDoc and TSDoc, rustdoc and godoc. Use when adding or fixing doc comments, docstrings or API reference pages.
---

# API documentation

## Source of truth

- Document what the code does now. Read the implementation and not only the signature, to learn defaults, validation, side effects, raised errors and edge-case behavior.
- Read callers and tests to see intended use and realistic examples.
- If code and an existing comment disagree, the code wins and the comment is fixed. If the code looks wrong, report it. Do not document a bug as a feature and do not change behavior while documenting.
- Start with the public surface (exported or `pub` items, public classes and methods, HTTP endpoints, CLI commands, config keys). Private helpers get a comment only when the reason behind them is not obvious.

## What every entry needs

1. A summary line. One sentence from the caller's view, starting with a verb ("Parses", "Returns"), not with "This function".
2. Parameters with meaning, units, allowed range, default, whether null or empty is accepted, and whether the argument is modified.
3. The return value and its shape, including what comes back for empty and not-found cases.
4. Errors. Each exception, error value, rejection or panic with the condition that triggers it.
5. Side effects and requirements, such as I/O, network, global state, locking, thread safety, blocking or async, required call order, cost traps (loads the whole file, quadratic time).
6. A short, realistic, runnable example.
7. Deprecation notes with the replacement, where relevant.

Do not restate the signature in words ("id is the id"). Say what the name does not say, such as format, units, constraints and the relation to other parameters. Do not narrate the implementation line by line.

## Conventions

Python. Follow the docstring style the project already uses (Google, NumPy or reST). Google style:

```python
def fetch_user(user_id: int, *, timeout: float = 5.0) -> User:
    """Fetch a user by id from the accounts service.

    Args:
        user_id: Numeric account id. Must be positive.
        timeout: Seconds to wait for the response.

    Returns:
        The user record. Disabled accounts are returned too.

    Raises:
        UserNotFound: If no account has this id.
        TimeoutError: If the service does not answer within ``timeout``.
    """
```

Types stay in the annotations and are not repeated in the docstring. `>>>` examples are checked with `python -m doctest file.py`.

TypeScript and JavaScript (TSDoc, JSDoc):

```ts
/**
 * Retries an async operation with exponential backoff.
 *
 * @param op - Operation to run. Called again after each rejection.
 * @param options - `attempts` (default 3) and `baseDelayMs` (default 100).
 * @returns The first fulfilled value of `op`.
 * @throws The last rejection if every attempt fails.
 * @example
 * const data = await retry(() => fetchJson(url), { attempts: 5 });
 */
export async function retry<T>(op: () => Promise<T>, options?: RetryOptions): Promise<T>
```

In TypeScript do not repeat types in the tags. In plain JavaScript add them (`@param {string} name`). Use `@deprecated` and name the replacement.

Rust (rustdoc):

````rust
/// Parses a duration such as `"1h30m"` or `"45s"`.
///
/// # Errors
///
/// Returns [`ParseError::Empty`] for an empty string and
/// [`ParseError::UnknownUnit`] for a unit other than `h`, `m` or `s`.
///
/// # Examples
///
/// ```
/// use mycrate::parse_duration;
/// assert_eq!(parse_duration("90s")?.as_secs(), 90);
/// # Ok::<(), mycrate::ParseError>(())
/// ```
pub fn parse_duration(s: &str) -> Result<Duration, ParseError> {
````

Standard sections are `# Errors`, `# Panics`, `# Safety` (required on `unsafe fn`) and `# Examples`. Use `//!` for crate and module docs. Examples are compiled and run by `cargo test --doc`, and lines starting with `# ` are hidden but still compiled. Build with `cargo doc --no-deps`.

Go (godoc):

```go
// ParseDuration parses a duration such as "1h30m" or "45s".
// It returns ErrEmpty for an empty string and ErrUnknownUnit
// for a unit other than h, m or s.
func ParseDuration(s string) (time.Duration, error) {
```

The comment starts with the name of the item, uses full sentences, and sits directly above the declaration. The package comment starts with `// Package name`. Runnable examples are `func ExampleParseDuration()` in a `_test.go` file with an `// Output:` comment, and `go test` checks them. Read the result with `go doc ./pkg ParseDuration`.

Other languages follow what the project already uses (Javadoc, C# XML comments, Doxygen). Copy the style of the best-documented file nearby.

## Keep examples working

- Prefer example forms that the toolchain executes, such as doctest, rustdoc tests, Go `Example` functions, or snippets included from tested files.
- Otherwise run the example once in a scratch file outside the source tree before putting it in the docs.
- Examples use the public API only, include their imports, avoid network and secrets, and show the result (`// => 42`).
- When a signature changes, search docs and README for the name and update every example.

## Reference pages (HTTP, CLI, configuration)

- Endpoint: method and path, authentication, parameters (path, query, body, with types and whether required), response shape and status codes, error responses, and one request and response example.
- CLI: synopsis, every flag with its default, exit codes and an example. Compare with the real `--help` output.
- Configuration: key, type, default, effect and an example. Verify against the code that reads it.
- If reference docs are generated (OpenAPI, typedoc, Sphinx, mkdocs), edit the source comments or the spec and regenerate. Do not hand-edit generated files.

## Rules while editing

- Only comments and docs change. No changes to behavior, signatures, formatting or imports. Run the build, linter and doc tests afterwards to prove nothing broke.
- Match the surrounding style (line width, tag order, tense, language).
- Delete comments that are wrong or that only repeat the code. Do not comment every line.
- If behavior is unclear from the code, list it as a question in your report and do not guess.

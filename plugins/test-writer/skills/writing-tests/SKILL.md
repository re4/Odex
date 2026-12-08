---
name: writing-tests
description: How to write good automated tests in an existing project, covering framework discovery, behavior-focused cases, arrange act assert structure, edge cases and error paths, determinism, and proving that a new test can fail, with notes for pytest, Jest, Vitest, cargo test and go test. Use when adding or changing unit or integration tests.
---

# Writing tests

## 1. Learn the project's conventions first

- Find the framework and the command in `package.json` (scripts, devDependencies), `pyproject.toml`, `pytest.ini`, `tox.ini`, `Cargo.toml`, `go.mod`, `Makefile` and the CI workflow files.
- Find existing tests near the code (`tests/`, `__tests__/`, `*.test.ts`, `*.spec.ts`, `test_*.py`, `*_test.go`, `#[cfg(test)]`). Read two or three and copy their layout, naming, fixtures, helpers, assertion style and mocking approach.
- Run the existing tests for that area before writing anything, so you know the starting state and how long they take.
- Do not add a new test framework, assertion library or mocking library unless asked.

## 2. Decide what to test

Read the code under test and list its behaviors as "given X, when Y, then Z".

- The main success path of each public function, method or endpoint.
- Boundaries such as empty, one, many, maximum, zero, negative, null or None, whitespace, unicode, duplicates, unsorted input.
- Error paths such as invalid input, missing file, timeout, permission denied, failing dependency. Assert the specific error type and a part of the message.
- State transitions and repeated calls (calling twice, calling in another order).
- One regression test per fixed bug, which fails on the old code.

Skip trivial accessors, framework and third-party behavior, and private helpers that the public API already exercises.

## 3. Shape of a test

- Test behavior through the public interface, not implementation details. A refactoring that keeps behavior must keep the tests green. Do not assert on private fields, internal call order or exact log text unless that is the contract.
- Arrange, act, assert. One act per test.
- One reason to fail. A test checks one behavior, and several asserts are fine when they describe the same outcome.
- The name states the behavior, such as `test_parse_rejects_empty_input` or `returns 404 when the user does not exist`.
- Expected values are literals. Do not recompute them with the same logic as the code under test.
- Use table-driven or parametrized tests for many input and output pairs.
- Each test creates its own data and cleans up. No dependence on test order or on leftovers of other tests.
- Mock only boundaries you do not own or that are slow or nondeterministic (network, clock, randomness, external services). Prefer real objects and in-memory fakes over mocks of your own classes.

## 4. Determinism

- No sleeping. Await the result, wait for a condition, or use fake timers.
- No real network. Use a local fake server, recorded responses or an injected client.
- Inject or freeze the clock. Never assert against the current time. Fix time zone and locale where they matter.
- Seed or inject random generators.
- Use the framework's temporary directories (`tmp_path`, `t.TempDir()`, `tempfile`), never the repository tree or the user's home.
- Do not depend on environment variables, machine paths, or map and set iteration order.

## 5. Run, then prove the test can fail

1. Run only the new tests, then the whole suite.
2. For each new test, break the code under test briefly (flip a condition, return a constant) or invert the expectation, and watch the test fail with a clear message. Restore the code. A test that cannot fail is worthless.
3. If a new test fails against the current code, find out whether the test or the code is wrong by reading docs, callers and the specification. If the code has a real bug, report it. Do not bend the test to match the bug, and do not change production code unless asked.
4. Run tests that involve async code or time several times.

## Ecosystem notes

pytest

```python
import pytest

@pytest.mark.parametrize("raw, expected", [("1", 1), (" 42 ", 42), ("-7", -7)])
def test_parse_int_accepts_valid_numbers(raw, expected):
    assert parse_int(raw) == expected

def test_parse_int_rejects_empty_string():
    with pytest.raises(ValueError, match="empty"):
        parse_int("")
```

Run `pytest path/test_x.py::test_name -q`, with `-x` to stop at the first failure and `-k expr` to filter. Useful fixtures are `tmp_path`, `monkeypatch` and `capsys`. Shared fixtures live in `conftest.py`.

Jest and Vitest

```ts
import { describe, expect, it, vi } from "vitest"; // Jest has these as globals, with jest.fn() instead of vi.fn()

describe("retry", () => {
  it("gives up after three failed attempts", async () => {
    const op = vi.fn().mockRejectedValue(new Error("down"));
    await expect(retry(op, { attempts: 3 })).rejects.toThrow("down");
    expect(op).toHaveBeenCalledTimes(3);
  });
});
```

Run `npx vitest run path/file.test.ts -t "name"` or `npx jest path/file.test.ts -t "name"`. Always `await` or return promises. Use fake timers (`vi.useFakeTimers()`, `jest.useFakeTimers()`) for timer code and restore mocks between tests. For UI, query by role and text with Testing Library, not by class name.

cargo test

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_rejects_empty_input() {
        assert_eq!(parse(""), Err(ParseError::Empty));
    }
}
```

Unit tests sit in the same file under `#[cfg(test)]`. Integration tests in `tests/*.rs` see only the public API. Run `cargo test -p <crate> <name_filter>`, adding `-- --nocapture` to see output. Use `#[should_panic(expected = "...")]` for panics. A test may return `Result<(), E>` so that `?` works.

go test

```go
func TestParse(t *testing.T) {
	cases := []struct {
		name, in string
		want     int
		wantErr  bool
	}{
		{"simple", "1", 1, false},
		{"empty", "", 0, true},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			got, err := Parse(tc.in)
			if (err != nil) != tc.wantErr || got != tc.want {
				t.Errorf("Parse(%q) = %d, %v; want %d, wantErr %v", tc.in, got, err, tc.want, tc.wantErr)
			}
		})
	}
}
```

Tests live in `*_test.go` next to the code. Run `go test ./pkg/... -run 'TestParse/empty' -count=1`, and add `-race` for concurrent code. Use `t.TempDir()`, `t.Cleanup()` and `httptest.NewServer`.

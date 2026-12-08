---
name: flaky-tests
description: Diagnosis and repair of intermittent test failures by reproducing with repetition, classifying the cause as ordering, shared state, timing, time, randomness or network, and applying the matching fix. Use when a test passes and fails without code changes, fails only in CI, or fails only when run together with other tests.
---

# Flaky tests

A flaky test has a real cause. The job is to find it, not to make the symptom disappear.

## Never

- Add automatic retries (retry options, rerun plugins, flaky markers) as the fix.
- Increase a sleep or timeout until it passes without knowing what is being waited for.
- Delete or loosen assertions, catch and ignore the failure, or skip the test to get a green run.
- Call it fixed after a single passing run.

If the cause cannot be found, report what was ruled out and propose quarantine to the user. Do not quarantine on your own.

## 1. Collect evidence

- The exact output of a failing run, with assertion, stack trace, test name, random seed if printed, CI job and operating system.
- The conditions. Does it fail alone or only within the whole suite? Only in CI? Only in parallel? Only at certain times of day?
- History from `git log -p -- <test file>` and recent changes to the code under test and to shared fixtures.

## 2. Reproduce with repetition

```sh
# pytest
for i in $(seq 50); do pytest "tests/test_x.py::test_name" -x -q || break; done
pytest --count=50 -x "tests/test_x.py::test_name"   # needs pytest-repeat
pytest -p no:randomly                                # fixed order, if pytest-randomly is installed
pytest --randomly-seed=1234                          # replay a reported random order
pytest -n 4                                          # parallel, needs pytest-xdist

# Jest and Vitest
for i in $(seq 30); do npx jest path/file.test.ts -t "name" || break; done
npx jest --runInBand                                 # serial, compare with the parallel default
npx vitest run path/file.test.ts --sequence.shuffle --sequence.seed=1234
npx vitest run --no-file-parallelism

# Rust
for i in $(seq 50); do cargo test test_name -- --nocapture || break; done
cargo test -- --test-threads=1                       # serial, tests run in parallel by default

# Go
go test ./pkg -run 'TestName$' -count=100 -failfast
go test ./pkg -race -shuffle=on                      # prints the seed, replay with -shuffle=<seed>
```

In PowerShell write the loop as `foreach ($i in 1..50) { pytest tests/test_x.py -x -q; if ($LASTEXITCODE -ne 0) { break } }`.

- Record the failure rate before the fix, for example 7 of 100. It is needed to judge the fix.
- Reproduce under stress too. Run it together with the full suite or under CPU load, because timing bugs show on slow machines.
- Narrow an order dependency by halving. Run the failing test after half of the tests that precede it, keep the half that still fails, and repeat until one polluting test remains.

## 3. Classify and fix

Ordering and shared state

- Signs: fails only with other tests or in another order and passes alone, or passes only after some other test.
- Causes: module-level, global or singleton state, class attributes, caches, environment variables, working directory, patches that are not restored, shared database rows, shared temporary files, fixed ports, leftover mocks or timers.
- Fix: every test builds and tears down its own state. Reset singletons in setup, use unique temporary directories and port 0, roll back a transaction per test, restore mocks after each test. Fix the polluting test, not only the victim.

Timing and async

- Signs: fails more often on slow or loaded machines, with errors such as "element not found", "timeout" or "expected 1 call, got 0".
- Causes: `sleep` used as synchronization, a missing `await`, asserting before a callback or event fired, background tasks nobody waits for, debounce or animation timers, races between threads.
- Fix: wait for the condition or event itself. Await the promise, join the thread, use a channel or latch, or poll with a deadline in UI tests. Use fake timers and advance them explicitly. Let the code expose completion by returning the promise or handle. A real data race is fixed in the production code and confirmed with a race detector (`go test -race`, ThreadSanitizer).

Time and dates

- Signs: fails around midnight, at month end, at daylight saving changes, in another time zone, or after a fixed date has passed.
- Fix: inject or freeze the clock (`freezegun`, `time-machine`, `vi.setSystemTime`, a clock interface). Set the time zone explicitly (`TZ=UTC`). Use tolerances only for measured durations. No hardcoded "next year" dates.

Randomness

- Signs: fails rarely and with different values each time. Typical in property tests, unordered collection output, and uuid or random ids in assertions.
- Fix: seed the generator and log the seed, or inject it. Sort or compare as sets when order is not part of the contract. If a random input exposed a real bug, keep that input as a fixed regression test and fix the code.

Network and external services

- Signs: DNS or connection errors, timeouts, rate limits, fails only in CI or offline.
- Fix: no real network in unit tests. Use a local fake server (`httptest.NewServer`, `msw`, `responses`, WireMock), an injected client or recorded fixtures. Bind to `127.0.0.1:0`. For containers, wait for a readiness check and not for a sleep.

Resources and environment

- Signs: fails only on one operating system or CI image, "too many open files", "address already in use", path separator or case sensitivity problems, locale-dependent output.
- Fix: close handles, use unique ports and paths, use path-joining APIs, set locale and encoding explicitly, and do not depend on machine speed or core count.

## 4. Prove the fix

- Explain the mechanism in one or two sentences, naming the interleaving or state that made the test fail. If you cannot, the cause is not found yet.
- Run again with the same repetition and conditions that reproduced it. At least 100 runs, or ten times the earlier interval between failures, with zero failures.
- Run the full suite in normal and in shuffled order.
- Keep assertions at least as strict as before.
- Report the cause, the fix, the failure rate before and after, and anything that still looks suspicious.

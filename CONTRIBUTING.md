# Contributing

This project follows the [umpty handbook](https://github.com/umpty/handbook). Read `process.md` there before the first change.

```sh
make check
```

runs the lint, tests and audit of CI. `make fmt` formats. A change is ready when `make check` passes.

## Requirements

- macOS
- Rust through [rustup](https://rustup.rs); the toolchain is pinned in `rust-toolchain.toml`
- make
- `make setup` installs the remaining tools

## Tests that open many files

- `make test` opens at most 7,000 files at a time, with limits that are given to the program a few thousand above what is open already. It never changes a limit of the system.
- The tests with a guard that ends programs only run in a virtual Mac, as the workers of GitHub are, and fail elsewhere. When one goes wrong it could end a program of yours. `FILEGUARD_TESTS_MAY_END=1` allows them anyway. A guard of a test stops by itself when the test is gone.
- `live/full.sh` fills the table of the whole system, and `live/service.sh` turns the real service on and off. Both refuse to run on a Mac that is not a virtual one. Each scenario of `full.sh` has a limit of its own and a log, which the workflow keeps. The workflow `live` runs them for every pull request.
- No test shows a notification. A build for tests cannot, and the tests give the guard a program that writes down what it would have shown.

## Deviations

- macOS only: the table, its limits and the way to read them are different on every other system.
- `src/banner.rs` is left out of the coverage. It only works inside the application that `fileguard on` makes and shows real notifications. `live/notice.sh` runs it.

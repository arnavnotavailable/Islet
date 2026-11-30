# Contributing to Islet

Thank you for your interest in contributing to Islet!

## Before You Start

- **Open an issue first** before starting large architectural changes or new features so we can align on scope and fit.
- **Keep Islet lightweight:** Islet is built in native Rust + Win32/WinRT via the `windows` crate as a single `.exe` with no Electron, WebView, .NET, XAML, or Qt. Avoid adding heavy dependencies or frameworks.
- **Respect resource & privacy budgets:**
  - Idle CPU usage should remain ~0% (event-driven timers/hooks; no busy polling).
  - Memory footprint and binary size should stay minimal.
  - No telemetry or unexpected outbound network requests.

## Prerequisites

- **OS:** Windows 10 (19041+) or Windows 11
- **Toolchain:** Rust (stable, MSVC toolchain)
- **Build Tools:** Visual Studio Build Tools with the **Desktop development with C++** workload

## Development Workflow

1. Fork this repository and clone your fork.
2. Create a new branch from `main` for your fix or feature:
   ```powershell
   git checkout -b feat/your-feature-name
   ```
3. Make your changes cleanly and minimally, matching existing patterns in `src/`.
4. Verify locally before opening a Pull Request:
   ```powershell
   cargo test
   cargo clippy --all-targets
   cargo build --release
   ```
   > **Note:** On machines with low free commit memory, `rustc` can run out of memory compiling the `windows` crate. Use `cargo build -j 1` if needed.
5. If your change affects rendering, animations, timers, or background threads, measure resource usage with:
   ```powershell
   ./perf/measure.ps1
   ```
6. Commit your changes and open a Pull Request against `main`.

## License

By contributing, you agree that your contributions will be licensed under the MIT License (see [LICENSE](LICENSE)).

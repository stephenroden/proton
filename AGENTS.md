# Repository Guidelines

## Project Structure & Module Organization
This workspace is centered on:
- `src/`: Rust crate with emulator source (CPU, VIA, video, audio, bus, disc, and entrypoint modules).
- `packaging/`: macOS app bundle resources.
- `README.md`, `LICENSE`, and repository metadata at the root.

Primary code changes should stay in `src/`. Keep modules focused by hardware domain (for example `src/via/`, `src/cpu/`, `src/disc/`).

## Build, Test, and Development Commands
Run commands from repository root unless noted.
- `cargo run`: build and launch emulator window.
- `cargo test`: run unit tests.
- `cargo check`: fast compile checks without linking.
- `cargo fmt`: format Rust code.
- `cargo clippy -- -D warnings`: lint and treat warnings as errors.

## Coding Style & Naming Conventions
- Rust 2024 edition with standard `rustfmt` defaults (4-space indentation).
- Use `snake_case` for functions/modules/files, `PascalCase` for types, `SCREAMING_SNAKE_CASE` for constants.
- Keep public APIs minimal; prefer module-private helpers unless cross-module use is required.
- Organize tests next to implementation using `mod tests` blocks.
- Prefer idiomatic Rust and standard library facilities over ad-hoc patterns.
- Keep ownership, borrowing, error handling, and type boundaries explicit and simple.
- Avoid quick fixes that increase hidden state, special cases, or implicit coupling between subsystems.
- Treat `cargo fmt` and `cargo clippy -- -D warnings` as part of the expected quality bar, not optional cleanup.

## Emulator Accuracy Principles
- Prioritize complete hardware modeling over title-specific or disc-specific patches.
- Do not take shortcut fixes that merely make a title look better if they move behavior away from the real machine.
- Prefer the closest practical hardware emulation, even when that requires deeper or broader changes across CPU, bus, video, VIA, or timing code.
- When a game exposes a bug, fix the underlying hardware behavior generically so the change applies to other software too.
- Use primary sources where possible: BBC MOS disassembly, hardware documentation, and observed machine behavior.
- Avoid special-casing individual programs unless the real hardware itself has a corresponding quirk that must be modeled.
- Keep behavior aligned across all supported display and I/O modes; do not fix one mode by regressing another.
- Prefer small, well-scoped changes, but judge them by whether they move the emulator toward full hardware support rather than toward a one-off workaround.
- When there is a tradeoff between a local rendering workaround and a deeper timing or bus-accuracy fix, prefer the deeper hardware-accurate fix.

## Testing Guidelines
- Framework: Rust built-in test harness (`#[test]`).
- Existing examples: `src/bbc.rs`, `src/via/system_via.rs`.
- Test names should describe behavior, e.g. `irq_asserts_on_ca2_edge`.
- Run `cargo test` before opening a PR. Add tests for bug fixes and for new hardware behavior paths.
- For emulator fixes, add regression coverage at the hardware-behavior level, not only for the specific title that exposed the issue.
- When changing decoding, timing, video, audio, or I/O behavior, prefer tests that exercise all relevant modes and representative edge cases.

## Commit & Pull Request Guidelines
The repository may start from a fresh history, so use this baseline:
- Commit messages: imperative, concise subject (<=72 chars), optional body for rationale.
- Recommended pattern: `area: short action` (example: `via: fix IFR clear-on-read behavior`).
- PRs should include: problem summary, approach, tests run, and any emulator-visible behavior changes (screenshots/log snippets if UI/boot output changed).

## Configuration & Assets
- Emulator startup depends on BBC ROM assets being available locally or downloadable at first launch.
- Managed downloaded assets default to `~/Documents/Acorn Proton`.
- Optional local fixture directories may exist during development, but do not hardcode machine-local absolute paths.
- Do not commit build artifacts (`target/` is ignored).

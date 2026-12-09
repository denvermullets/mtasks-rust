# jait-term-ffi (C1, JRAN-150)

The phone's Terminal core. UniFFI 0.33.0 (exact pin, same as jait-ffi), proc-macro style (`uniffi::setup_scaffolding!()`, no UDL). Workspace member, NOT a default member: build it with `-p jait-term-ffi`. Crate types `cdylib` + `lib`; version 0.1.0 matches the `core-v*` tag.

## Layout (`crates/jait-term-ffi/src`)
- `lib.rs`: `TermCore` (the one `uniffi::Object`): `new(data_dir, Arc<dyn SecretStore>)`, `set_listener`, `hosts()`. Every new call is a method here.
- `error.rs`: `TermError` (flat UniFFI error -> Kotlin `TermException`): Storage, Setup, SecretStore. Add a variant per failure kind.
- `secrets.rs`: `SecretStore` foreign trait (get/put/delete by host_id, bytes) + `SecretStoreError`. The device secret never touches disk in Rust.
- `changes.rs`: `TermListener` + `TermChange {Hosts, Roster}`; `Emitter::emit(vec![..])` queues to ONE thread named `jait-term-events` (same pattern as jait-ffi's `ChangeListener`). `TermCore` keeps an `emitter` field: use `self.emitter.emit(..)` after a change, then drop the `#[allow(dead_code)]`s.
- `hosts.rs`: `PairedHost` record and `HostBook`, a JSON file `term-hosts.json` in the data dir (written via temp + rename in `save()`; C3 is the first writer).
- `terminal_thread.rs`: `Owner<T>`: threading model. libghostty-vt `Terminal`/`RenderState` are !Send, so build each on its own thread: `Owner::spawn("name", || make_value())` then `owner.with(|v| ...)` ships a closure and returns its result. Terminal handles in C7+ should wrap an `Owner`.
- `bin/uniffi-bindgen.rs`: `cargo run -p jait-term-ffi --features bindgen --bin uniffi-bindgen -- generate --library target/<t>/release/libjait_term_ffi.so --language kotlin --out-dir <dir>`. Bindings are never committed.

## Add a call
1. Method in `#[uniffi::export] impl TermCore` (blocking calls: document "call off the main thread, never from a callback"; return `Result<_, TermError>`). New records/enums derive `uniffi::Record` / `uniffi::Enum`, in their own module, re-exported from `lib.rs`.
2. Emit a `TermChange` if a query result changed.
3. Test in `crates/jait-term-ffi/tests/`; add a line to `CHANGELOG.md` (Kotlin-facing names).

## Tests
`tests/open.rs` has `MemorySecrets` (in-memory `SecretStore`, copy it into new test files) and a temp-dir helper. Unit test in `changes.rs` checks the callback thread name. Run: `cargo test -p jait-term-ffi`.
Driving a real `jait_host::testing::TestHost` as a Paired device is NOT set up in C1 (the crate has no connection yet, and jait-host is not a dependency). C3/C5 should add `jait-host` as a `[dev-dependencies]` entry and start `TestHost::start()` from tests, as jait-host's own tests do (`crates/jait-host/src/testing.rs`).

## Android
Prove it: `cargo ndk --platform 26 -t arm64-v8a check -p jait-term-ffi` (Zig 0.17.1 on PATH via mise, needed because jait-term pulls libghostty-vt-sys). Dependencies must stay Android-clean (no iced, no desktop-only crates); jait-host-client rule applies. A1 (JRAN-155) links this cdylib next to jait-ffi (re-export from one cdylib or a second cdylib), passes `--platform 26`, generates bindings into the build dir, keeps the `.so` 16 KB aligned.

# Migrating from the Go library

This is a port of `github.com/darysp/iec61850` to Rust. The wire protocol is
unchanged — a Rust client talks to a Go server and the reverse — and the test
suite checks the same byte sequences. What follows is everything that is *not*
a one-for-one translation, and why.

## Mapping at a glance

| Go | Rust |
|---|---|
| `pkg/model` | `crates/model` → `iec61850-model` |
| `pkg/scl` | `crates/scl` → `iec61850-scl` |
| `pkg/mms` | `crates/mms` → `iec61850-mms` |
| `pkg/goose` | `crates/goose` → `iec61850-goose` |
| `pkg/sv` | `crates/sv` → `iec61850-sv` |
| `pkg/l2` | `crates/l2` → `iec61850-l2` |
| `pkg/security` | `crates/security` → `iec61850-security` |
| `pkg/sim` | `crates/sim` → `iec61850-sim` |
| `internal/ber` | `crates/ber` → `iec61850-ber` |
| (the three copies of the `Data` codec) | `crates/data` → `iec61850-data` |
| `examples/*/main.go`, `cmd/zzprobe` | `examples/src/bin/*.rs` |
| `studio/*.go` (Wails) | `studio/studio-core` (logic) + `studio/src-tauri` (shell) |

Names follow Rust convention: `NewServer` → `Server::new`, `GetNameList` →
`get_name_list`, `SBOEnhanced` → `SboEnhanced`. Go's `(value, error)` pairs
become `Result<T, E>`, and `(value, ok)` pairs become `Option<T>`.

## Structural changes

**`interface{}` became the `Value` enum.** Go passed application values as
`interface{}` and type-switched at every encoder. `model::Value` names exactly
the variants the encoders accepted, so an unsupported value is now a compile
error instead of a silent `default:` branch. `Value::RawBitString` carries the
content octets GOOSE delivers, and `Value::BitString` the decoded bits.

**One `Data` codec instead of three.** The MMS, GOOSE and SV packages each
carried their own copy of the `Data` CHOICE encoder, and they had drifted: the
MMS copy dropped the `ClockFailure` and `ClockNotSync` bits when decoding
`UtcTime`. `iec61850-data` is the single implementation, and it keeps the whole
time-quality octet. **This is a behaviour change**: a timestamp read over MMS
now reports clock-failure and not-synchronised correctly.

**The security traits moved down.** In Go, `pkg/security` imported `pkg/mms`
for `AuditEvent` and `Permission`. In Rust that is a dependency cycle, so
`Permission`, `Association`, `AuditEvent`, `Authorizer`, `AuditLogger` and
`Authenticator` live in `iec61850-security`, which the protocol crates depend
on. Application code that implemented `mms.Authorizer` now implements
`iec61850_security::Authorizer`.

**Shared link-layer framing.** `goose.Frame` and `sv.Frame` duplicated the
Ethernet, VLAN and application-header byte handling. Both now delegate to
`iec61850_l2::link`, keeping their own `Frame` types.

## Concurrency

Goroutines became tokio tasks, `chan` became `tokio::sync::mpsc` or
`broadcast`, and `context.Context` became `tokio_util::sync::CancellationToken`.
Every long-running loop — publishers, subscribers, the report manager, the MMS
server — takes a `CancellationToken` where Go took a `ctx`.

Two places needed more than a mechanical translation:

- **The report push path no longer blocks under a lock.** Go's report manager
  called a `sendFn` that wrote to the socket while holding its own lock, so one
  slow client stalled every report. Each connection now owns an unbounded
  channel drained by a writer task; the manager only enqueues.
- **NaN no longer reports a change every scan.** Go compared values by their
  formatted string, which made `NaN == NaN` true by accident. Comparing
  `Value`s directly would make a NaN measurand fire a data-change report every
  10 ms scan, so `value_changed` handles NaN explicitly: NaN to NaN is not a
  change, NaN to a number is.

## Behaviour differences worth knowing

1. **UtcTime quality bits survive an MMS round trip** (above). If you relied on
   reading back a timestamp with those bits cleared, they are now preserved.
2. **`skip_verify` TLS is gone.** rustls has no "accept any certificate" mode,
   and adding one would defeat IEC 62351-4 on a substation network. The Studio
   refuses the option with a message instead of silently downgrading; supply a
   CA file. Library users who need a custom trust decision can build their own
   `rustls::ClientConfig` and pass it to `ClientConfig::with_tls`.
3. **Analog drift is reproducible.** Go used `math/rand.NormFloat64` seeded
   globally; `SclIed` carries its own small generator, so a simulator's drift
   is deterministic per instance and tests can assert on it.
4. **Pointer-keyed maps became name-keyed.** The SCL template builder keyed a
   map by `*DataAttribute` and the simulator by `*LogicalDevice`; both now key
   by dotted path and logical-device name, which does not depend on allocation
   identity.
5. **`Logf` became a `Logger` closure.** Rust has no variadic closures, so
   `Logf: func(string, ...interface{})` became
   `Logger = Arc<dyn Fn(&str) + Send + Sync>`: callers format the line.
6. **Raw bit strings print as bits.** `Value`'s `Display` renders content octets
   as the bits they carry (`10`), not as hex (`0680`), since the leading octet
   is the unused-bit count and hex misleads.
7. **Dialogs are one implementation.** The Studio's macOS open panel was
   hand-written in Objective-C through cgo because Wails' own dialog misbehaved;
   `tauri-plugin-dialog` covers every platform, so `dialog_darwin.go` and
   `dialog_other.go` have no counterpart.

## The Studio

The Go application bound its backend methods directly to Wails, so nothing
could be tested without a window; `studio/app_test.go` and `studio/sld_test.go`
were the only coverage. The port splits it:

- **`studio/studio-core`** is a plain library crate holding every behaviour —
  associations, discovery, read/write, reporting, control, simulators, the
  GOOSE monitor and publisher, single-line diagrams, test plans, profiles and
  log export. It has 56 unit tests and needs no GUI, no display and no webview
  libraries. Where the Go code called `runtime.EventsEmit` or a native dialog,
  it now calls the `EventSink` and `FileDialogs` traits.
- **`studio/src-tauri`** is the window: 43 `#[tauri::command]` wrappers, the two
  trait implementations, and the configuration. It is the only part that needs
  the host's webview development libraries to build.

The UI is unchanged. `dist/app.js`, `dist/hmi.js` and `dist/style.css` are the
same files; one new `dist/tauri-bridge.js` installs `window.go.main.App` and
`window.runtime.EventsOn` over Tauri's `invoke` and `listen`, mapping each
method's positional arguments to named ones. That kept 2,000 lines of working
UI out of the port.

## Building

| Go | Rust |
|---|---|
| `go build ./...` | `cargo build --workspace` |
| `go test ./...` | `cargo test --workspace` |
| `go test -race ./...` | tokio tests run concurrently; data races are a compile error |
| `go vet ./...` | `cargo clippy --workspace --all-targets` |
| `make studio` | `cd studio/src-tauri && cargo tauri build` |
| `make studio-dev` | `cd studio/src-tauri && cargo tauri dev` |
| `make studio-test` | `cargo test -p iec61850-studio-core` |
| `go run ./examples/mms_server` | `cargo run -p iec61850-examples --bin mms_server` |

The Studio shell needs the Tauri CLI (`cargo install tauri-cli --version "^2"`)
and, on Linux, `libwebkit2gtk-4.1-dev libgtk-3-dev libsoup-3.0-dev
libjavascriptcoregtk-4.1-dev`. The library workspace needs none of that: the
Tauri crate is its own workspace precisely so `cargo test` at the root never
builds a GUI.

## Dependencies

Go's zero-dependency philosophy did not survive, by choice: Rust's ecosystem
has mature, audited crates for exactly the pieces that were hand-written.

| Need | Go | Rust |
|---|---|---|
| Async runtime | goroutines | `tokio` |
| TLS | `crypto/tls` | `rustls` + `tokio-rustls` |
| Certificate issuing | `crypto/x509` | `rcgen`, `x509-parser` |
| Hashing / HMAC | `crypto/sha256`, `crypto/hmac` | `sha2`, `hmac`, `subtle` |
| XML | `encoding/xml` | `quick-xml` (serde) |
| JSON | `encoding/json` | `serde_json` |
| Time | `time` | `chrono` |
| Sockets | `net`, `syscall` | `socket2`, `libc` |
| Errors | `fmt.Errorf("%w")` | `thiserror` |
| CLI flags | `flag` | `clap` |

`#![forbid(unsafe_code)]` holds everywhere except `crates/l2/src/raw`, where
the AF_PACKET and BPF sockets need libc calls; each one carries a `SAFETY`
comment.

## What was verified, and what to check on your machine

Everything in this document was built and tested on Linux: 405 tests across the
ten library crates and the Studio backend, `cargo clippy --all-targets` clean,
`cargo fmt` clean, and the Tauri shell compiles (`cargo check` in
`studio/src-tauri`) against Tauri 2 and `tauri-plugin-dialog`.

Two things need your machine:

- **The macOS BPF capture path** could not be compiled here, since the port ran
  on Linux. Its ioctl numbers were computed from the BSD `_IOC` encoding and
  unit-tested against the published values in `<net/bpf.h>`, but capture on a
  Mac is worth verifying once against real traffic.
- **The Studio bundle.** `cargo check` passes here; producing the `.app` and
  `.dmg` needs macOS, and the platform icon formats come from one command:
  `cd studio/src-tauri && cargo tauri icon icons/icon.png`.

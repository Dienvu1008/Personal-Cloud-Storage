# ADR-0003: Flutter–Rust bridge and a core that outlives the UI

Status: Proposed
Locked decisions touched: LD-02 (Flutter + Rust), flutter_rust_bridge named in spec §5, INV-17, INV-28 (proposed)

## Context
The spec names flutter_rust_bridge. INV-17 says the UI is not the authority for transfer state. On Android, the Activity and the Flutter engine can be destroyed while the process lives, and the process can be killed at any moment. Transfers must continue under a foreground service or job without a Dart isolate.

## Decision
1. Use `flutter_rust_bridge` 2.13.0 (stable at review time; the installed `flutter_rust_bridge_codegen` is also 2.13.0). Pin the Dart package and the Rust crate to the same version. Avoid the 2.14 beta.
2. Only `pcs-core-api` is exposed. It contains DTOs and thin handlers. Domain types never cross.
3. Interaction model:
   - **Commands**: idempotent, with `command_id`. Destructive ones require a `Confirmation` value.
   - **Queries**: keyset-paginated, bounded.
   - **Events**: one ordered stream with `event_seq`. The UI treats events as invalidation hints and re-queries. A resync call lets the UI catch up after a gap.
4. Lifecycle is separate from the UI: `core_start(config)`, `core_shutdown()`. The core owns its Tokio runtime and threads.
5. Android: the foreground service or job entry point initializes the same core library through a small native entry (JNI or a C ABI) without a Flutter engine. If FRB cannot support this, a hand-written C ABI covers lifecycle and a small command channel, while FRB stays for the UI path.
6. Panics are caught at the boundary and become a fatal-error event and a clean shutdown.

## Alternatives considered
| Option | Pros | Cons |
|---|---|---|
| Hand-written `dart:ffi` plus cbindgen | Full control, no codegen dependency | Large manual surface, error-prone, no stream helpers |
| gRPC or local socket to a sidecar process (desktop) | Process isolation, crash containment | Not available on iOS, heavy on Android, extra packaging, security of a local port |
| `uniffi` | Mature for Kotlin and Swift | No first-class Dart support |
| Platform channels per platform | Idiomatic | Duplicated per platform, little reuse |

## Consequences
- Positive: Typed, generated API. Streams supported. One implementation per platform for the core.
- Negative: Codegen needs libclang (installed, `LIBCLANG_PATH` set). Generated code is large. Version coupling between Dart and Rust packages.
- Risk: Behavior of FRB with a long-lived core and Flutter engine restarts is unproven (R-10).

## Validation
- S-02: command, query, 10,000-event stream order check, core running without Flutter.
- S-06: foreground-service-hosted core on Android keeps a counter alive after the Activity is destroyed.
- Exit: both pass, or the fallback in point 5 is adopted and recorded.

## Open questions
Event stream backpressure policy when the UI is slow: drop-and-resync (proposed) versus block.

# Dial Mobile Integration Seam (`apps/mobile`)

Future iOS (SwiftUI) and Android (Kotlin/Compose) clients attach to the exact same `diald`
(`dial serve`) daemon and authenticated WebSocket relay used by CLI and Desktop — with **zero**
re-implemented conversation folding, command filtering, settings grouping, or lease arbitration.

## Shared Rust Core (`dial-client --features ffi`)

- **Crate:** `crates/dial-client` (Layer 9, zero engine or TUI dependencies)
- **Feature flag:** `cargo check -p dial-client --features ffi`
- **Entry module:** `crates/dial-client/src/ffi.rs` (`MobileSessionHandle`, `MobileSessionSnapshot`)
- **State shared identically across CLI, Desktop, and Mobile:**
  - `dial_client::Conversation` (transcript folding, tool runs, retry/gap recovery)
  - `dial_client::state::CommandIndex` (`/` & palette discovery + availability rules)
  - `dial_client::state::SettingsTreeBuilder` (sectioned settings projection)
  - `dial_client::state::SessionMux` (multi-session tabs + `LeaseRole::Writer | Observer`)

## Writer-Lease Handoff Flow

1. Mobile connects as `AttachRole::Observer` by default so watching an active desktop/CLI session
   never disrupts its single-writer JSONL journal.
2. Tapping **Take Control** sends `claim_writer` (`LeaseTransferMode::IfIdle` or explicit `Force`
   confirmation if a turn is active), cleanly demoting the previous writer to observer.

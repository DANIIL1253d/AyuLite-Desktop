# AyuLite Rust Implementation Plan

> Implement inline with superpowers:executing-plans; preserve a ledger in ../RUST-STATE.md.

**Goal:** Build a Windows Rust Telegram client with real authentication and text chats,
local deletion/edit retention, and an honest startup/memory measurement.
**Architecture:** eframe UI, Grammers worker, encrypted session and SQLite archive.
**Tech Stack:** Rust 1.99.1, eframe 0.33.3/glow/accesskit, Grammers 0.12.0,
rusqlite 0.38.0, Windows DPAPI.
**Spec:** design.md.

## Global constraints

- Separate Rust source, output and profile; preserve the C++ build and account data.
- No credential/session/message logging, imported profiles, test messages or automated login.
- Encrypted persistence; fail closed on invalid saved data.
- First-window readiness is distinct from network/chat readiness.
- Feature parity and 100–200 MB remain acceptance goals, not claimed results.

## Review focus

- Deletion IDs in one channel must not affect another channel or private dialogs.
- Repeated or late updates must not duplicate edits or resurrect a deleted record.
- Corrupt ciphertext must fail without replacing existing session data.
- Closing during network work must preserve session state and avoid a hung process.
- Older history pages and arriving updates must keep UI memory bounded and drafts intact.

## Task 1: Protected local data

- [x] RED: tests for DPAPI round-trip/tamper rejection, edit deduplication,
  channel deletion scope, monotonic deletion and bounded message retention.
- [x] GREEN: src/protect.rs, src/archive.rs, src/model.rs. src/lib.rs exports them.
- [x] Run cargo test --lib; no network/account data involved.

## Task 2: Telegram backend and protected session

- [x] RED: saved session survives reopen; bad ciphertext is preserved and rejected;
  read/online requests suppressed by Ghost Mode policy.
- [x] Implement src/session.rs and src/backend.rs using the published Grammers API.
- [x] Authentication only on user input, no automatic sign-up or messages.
- [x] Fetch pages, archive incoming/edited/deleted text, and commit complete update batches atomically with their checkpoint.
- [x] Run cargo test --lib and cargo check.

## Task 3: Native desktop app

- [x] Implement src/main.rs, src/app.rs, assets and build.rs.
- [x] Sidebar, chat list/search, history, composer, login and retention controls.
- [x] Show real backend state and explicit unsupported-content labels; no fake chats.
- [x] Preserve drafts after send errors; zero password/code input after submission.
- [x] cargo fmt --check; cargo clippy --all-targets -- -D warnings; cargo test.

## Task 4: Build and evidence

- [x] Release build with bounded jobs; verify PE/icon and package allowlisted files.
- [x] Three empty-profile launches; record window and connection readiness separately.
- [x] Fresh whole-change review and necessary fixes; authenticated checks remain pending.
- [x] Document feature matrix, hashes, benchmark scope and remaining work. Update wiki.

Authenticated runtime acceptance remains pending; see features.md. This checklist records the experimental first-stage implementation and unauthenticated evidence only.

# Third-party code

Grammers client and sender 0.12.0 are vendored from the published crates.
Upstream: https://codeberg.org/Lonami/grammers
Published source revision: e61cf8585e1e9969ab81eda9fb4725a1500e2d86.
Original copyright and MIT/Apache-2.0 notices are retained.

Local changes:

- `grammers-client/src/client/updates.rs`: a `next_batch` method exposes the
  complete buffered update batch for transactional archive consumers.
- `grammers-mtsender/src/updates_receiver.rs`: channel baselines discovered
  by dialog loading enter the live message boxes before socket updates;
  existing positions are preserved.

The application commits message data, deletion marks and its authoritative
update checkpoint together in SQLite. A single-batch acknowledgement prevents
the producer from advancing to another batch before that commit.

Other dependencies retain their own licenses. The Windows distribution includes
the generated dependency list and available license texts. SQLite is public domain.
The Segoe UI font, when available, is loaded from Windows and is not distributed.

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
- `grammers-mtsender/src/configuration.rs`, `sender_pool.rs` and `net/`:
  bounded HTTP CONNECT tunnels for the Windows system proxy, without additional
  runtime dependencies; the existing optional SOCKS API is retained.

The application commits message data, deletion marks and its authoritative
update checkpoint together in SQLite. A single-batch acknowledgement prevents
the producer from advancing to another batch before that commit.

Other dependencies retain their own licenses. The Windows distribution includes
the generated dependency list and available license texts. SQLite is public domain.
The Segoe UI font, when available, is loaded from Windows and is not distributed.

Settings icons in `assets/settings/` are grayscale masks from Telegram Desktop,
via AyuGram 7.2.9, source commit d4b7546e77f93ac4c9bb53a3fcf7e9ffbbecf1b5.
Original artwork copyright Telegram Desktop contributors; GPL-3.0-or-later,
as distributed in this project's LICENSE. Original source:
https://github.com/AyuGram/AyuGramDesktop/tree/v7.2.9/Telegram/Resources/icons/menu

Interface polish used the Unslop guidelines by Damir Sokolovsky (@heydamir),
licensed CC BY 4.0: https://heydamir.design/unslop
https://creativecommons.org/licenses/by/4.0/

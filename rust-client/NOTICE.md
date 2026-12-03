# Third-party code

Grammers client and sender 0.12.0 are vendored from the published crates.
Upstream: https://codeberg.org/Lonami/grammers
Published source revision: e61cf8585e1e9969ab81eda9fb4725a1500e2d86.
Original copyright and MIT/Apache-2.0 notices are retained.

Local changes:

- `grammers-client/src/client/auth.rs` and `mod.rs`: QR login-token export and
  import, server-directed DC migration and the existing 2FA flow; short-lived
  QR credentials are cleared when dropped.
- `grammers-client/src/client/dialogs.rs`: a `folder_id` selector gives the main
  chat list and archive independent unpinned pagination cursors. Scoped pinned
  lists are loaded separately with `get_pinned_dialogs`.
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

Voice playback uses Rodio/CPAL, Symphonia Ogg and symphonia-adapter-libopus.
The bundled libopus license (COPYING) is included in the dependency licenses.
The decoder and sound device start only on a playback request.
Symphonia 0.5.5 source and the original MPL-2.0 text are available at
https://github.com/pdeljanov/Symphonia/tree/6d533f26150953a882a6a111ebd13f0abf7129d5
The dasp_sample 0.11.0 MIT notice is retained from
https://github.com/RustAudio/dasp/tree/97c3bb9b2363c0b46ac1633858bf1054fd02a980
These two license files supplement crates which omit standalone notices.

Icons in `assets/settings/` and `assets/chat/` are grayscale masks from Telegram Desktop,
via AyuGram 7.2.9, source commit d4b7546e77f93ac4c9bb53a3fcf7e9ffbbecf1b5.
Original artwork copyright Telegram Desktop contributors; GPL-3.0-or-later,
as distributed in this project's LICENSE. Original source:
https://github.com/AyuGram/AyuGramDesktop/tree/v7.2.9/Telegram/Resources/icons

Chat layout measurements and the Night palette follow the same pinned source:
`dialogs/dialogs.style`, `window/window.style`, `info/info.style`,
`intro/intro.style` and `Resources/night.tdesktop-theme`.

Interface polish used the Unslop guidelines by Damir Sokolovsky (@heydamir),
licensed CC BY 4.0: https://heydamir.design/unslop
https://creativecommons.org/licenses/by/4.0/

Bundled `assets/themes/night.tdesktop-theme` comes from the same AyuGram revision.
`assets/themes/default.tdesktop-palette` is the unmodified Desktop App Toolkit
`Telegram/lib_ui/ui/colors.palette` at that revision. Its original notice and
legal reference are retained. Upstream: https://github.com/desktop-app/lib_ui

Full upstream license texts used by the Windows release packager are retained in scripts/licenses. They supplement published crates that omit standalone license files.

Color emoji in the picker are Twemoji graphics by Twitter, Inc. and other contributors,
CC BY 4.0. Source: https://github.com/jdecked/twemoji/tree/b6b55fef1e8636b540a6d016a4729ca8cdf2e60b
64 original PNG files are unchanged and bundled in assets/emoji.zip. The full graphics
license is in assets/emoji-LICENSE-GRAPHICS and ships in licenses/twemoji/ in releases.

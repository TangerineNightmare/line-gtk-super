# Fork notes

Line-GTK Super is a fork of [MidnightTale/Line-GTK](https://github.com/MidnightTale/Line-GTK).
The history is preserved: upstream commits keep their original authors, and this fork's
changes are separate commits on top.

## Upstream pull requests

At the time of the fork, upstream had these open pull requests, all based on upstream `4b85a0d`:

| PR | Author | Contents | Decision |
| --- | --- | --- | --- |
| [#12](https://github.com/MidnightTale/Line-GTK/pull/12) | WindyWin, with commits by shirafukayayoi | About 130 commits: reactions, quoted replies, mentions, unsend, read-receipt control, chat filters, pinned/hidden chats, albums, shared media, link previews, custom sticker library, message search, email/password login, Secret Service cache key, reconnect after sleep, bounded history, plain-LEGY default, Japanese and Vietnamese UI. Has CI. | **Base of this fork** (head `cc2a457`). |
| #4–#11 | yuki-kanemaru | Japanese UI, E2EE decryption fix (linejs 3.5.0), email login, chat-preview loading, call-history cards, read receipts, replies, category filter | **Already in #12.** |
| #1 | siraxuth | Reactions, unsend, receipts, multi-image, durable history, experimental video calls and Wayland screen sharing | **Not merged.** It conflicts with #12 in 24 core files and duplicates most of its features. The unique parts (video, screen sharing) are experimental. |
| #3 | nathawatc | AUR packaging using the system Deno | **Not merged.** Arch-only, and #12 rewrites the same PKGBUILDs. |

## Changes in this fork

| Commit subject | Why |
| --- | --- |
| Default UI and sidecar language to English | #12 defaults to Vietnamese |
| Allow LINE_GTK_LEGY_ENCRYPTED in the source-run sidecar | The compiled sidecar allowed the variable; source runs didn't |
| Add opt-in HTTP trace and escape toast text | Debugging login failures; toast text could break Pango markup |
| Remove unused food-poll modules | Dead code with a hard-coded street address and Google Maps/Places calls |
| Load link previews on click only | #12 fetched YouTube/TikTok/X previews as soon as a message was displayed |
| Update tests and formatting for English default and trace module | Tests follow the changes above |
| Translate messages through a LibreTranslate-compatible server | See [translation.md](translation.md) |
| Send E2EE videos the way the LINE app does | The LINE app rejected videos sent from Line-GTK (linejs #291); ports linejs 3.6.12's video upload fixes |
| Rotate portrait phone videos on GTK older than 4.16 | GTK 4.14 (Ubuntu 24.04) ignores the rotation tag, so portrait clips played sideways in the viewer |
| Seal text to users and groups from the first attempt | Text went out unsealed first and was only sealed on a retry; now sealed first, plain only when LINE says the peer can't take it |
| Show the album save path in its toast as plain text | A folder name with `&` or `<` hid the toast |

## Ported from other forks

Picked from [yuki-kanemaru/Line-GTK](https://github.com/yuki-kanemaru/Line-GTK),
[yu88569/Line-yux](https://github.com/yu88569/Line-yux),
[urguide/line-rust](https://github.com/urguide/line-rust),
[Coded5/Line-GTK](https://github.com/Coded5/Line-GTK),
[WindyWin/Line-GTK](https://github.com/WindyWin/Line-GTK) and
[ToRoPaPa/Line-GTK-TW](https://github.com/ToRoPaPa/Line-GTK-TW). Clean cherry-picks keep their
author; hand ports name their source commit in the commit message. Nothing ported adds a
prompt, a required dependency, a changed default or an automatic third-party request.

| Commit subject | Source | Notes |
| --- | --- | --- |
| GUI終了時にサイドカーが裏で残らないようstdin終了時に確実終了する | yuki `47a0127` | Cherry-pick. Sidecar exits when the GUI goes away |
| fix(sidecar): stop and reap protocol children on shutdown | Coded5 `ba230a5` | Cherry-pick |
| Write the linejs session file atomically | Coded5 `0311e16` | Atomic part only; no exclusive lock |
| Bound direct CDN downloads by time and size | Coded5 `f9b3e7a` | 60 s whole-body deadline and 64 MiB cap; hosts and redirects unchanged |
| Cap sidecar frames and keep lists on bad or failed refreshes | Coded5 `f24d4c9`, `e26918f` | 64 MiB frames, dropped one at a time; no Bubblewrap sandbox. Unknown-delivery state was already present |
| Check image dimensions before decoding photos and avatars | Coded5 `19e3b9d` | Limits admit 200 MP photos and long panoramas |
| Keep the session through longer outages and gateway failures | yux `8fa90bf`, `62e844e` | Longer boot retry, refreshed-token saving, automatic plain-LEGY fallback; plain default unchanged |
| Repair a device-type mismatch when restoring a session | yuki `d13c941` | Repair only |
| Give QR login 11 minutes before timing out | urguide `f05138c` | linejs bump handled separately |
| Shorten long download and cache file names to fit the limit | yux `fe886c2` | Keeps the extension instead of falling back to `.bin` |
| Measure emoji message height from the laid-out text | yuki `74119e6` | |
| ビデオ通話やグループ通話の着信・キャンセル時に発信者MIDと種別を正しく復元する | yuki `3de1f8d` | Cherry-pick |
| Close the incoming call when it is answered or ended elsewhere | yuki `392d815` | Notification stays on GIO |
| 通話ウィンドウに相手のアイコン画像と音量アイコンを表示する | yuki `4d8111e` | Cherry-pick, notification adapted to GIO |
| Add an opt-in microphone test to the audio settings | yux `1e7f022` | Mic test only, not the camera test or video calls |
| Open a staged photo in a view-only viewer | yuki `b49b133` | The paste queue itself (`3d313d1`) already existed |
| Add a send-key setting: Enter or Ctrl+Enter | yuki `8899440` | Default stays Enter |
| Add scheduled messages: create, edit and cancel | yuki `4d0de13`, `600fbc0`, `ed6baa4` | `164657b`/`4b958fd` not needed (drafts stay in memory) |
| Show received locations as a card with a map link | yux `ee3aab1`, `8209215` | Receiving only; no map tiles; linejs already decrypts locations |
| Add "Copy links" to the message menu | urguide `9e35271`, `ed51f8b` | Copying the whole message already existed |
| Add "Save as…" and "Show in folder" to photo and video menus | urguide `ccdd0fa` | |
| Page through history with the keyboard and show a jump button | urguide `88e8188`, `b079f07` | End is left to the composer while it has focus |
| Render Flex message cards with their native layout | yux `9e9e5e6` | Images show a placeholder; nothing is fetched |
| Update vendored linejs to 3.6.12 | — | Replaces the hand-ported video retag; thrift stays 0.20.0 |
| Update vendored linejs to 3.6.14 | — | Group-key fix (linejs #301); undici 7.30.5 |
| Keep sealed file names sealed and send plain media to non-E2EE peers | yux `9158ef7` | No plaintext `FILE_NAME` beside sealed files; Official Accounts get plain uploads |
| Send files under the name they were picked with | WindyWin `7c31cb7` | |
| Present the running window on a foreground launch | WindyWin `a34f108` | Cherry-pick. After a hidden autostart, the launcher showed nothing |
| Refresh listed chats on profile updates instead of adding rows | after ToRoPaPa `13f11f7` | |
| Jump to the next or previous unread chat with Alt+Shift+Down/Up | WindyWin `ec52bf2` | |
| Show the unread count on the dock and taskbar icon | WindyWin `8f44e6d` | Unity LauncherEntry; muted and hidden chats left out |
| Export a chat's saved history to a text file; CSV | WindyWin `2d92a0b`, `e73c17a` | From conversation settings; saved history only, nothing fetched |
| Forward a message to another chat | WindyWin `6f3d4df` | Text and files wait in the composer; stickers send on pick |
| Remind me about a message later | WindyWin `7e35dd2`, `dcf9804` | Ids and times only are saved; no notification-preview setting here, so it follows message notifications |
| Rename a friend from conversation settings | after yux `85c7a8a`, `614e4ca` | LINE's own display-name override; yux's sidebar menu not ported |
| Search chats, friends and saved messages from one window | WindyWin `02fe060`, `77f07ff`, `ccebc8b`, `0f8c93b`, `4b8c0be` | Ctrl+K and Ctrl+Shift+F; the sidebar chat filter stays |
| Show photos sent together as one grid | WindyWin `da73bf4`, `a07fb64` | |

Already present here, so not ported: the E2EE key checks of Coded5 `2348898`, `91732e3`,
`69cafe7`; the listener stall watchdog of yux `91e0be1`; multi-line input (yuki `845d810`);
LINE-emoji reactions with counts (yuki `4708e21`, `1b43675`); the paste queue (yuki
`3d313d1`); jump-to-original and quote sender names (urguide `38464e2`, `c7ea2e7`,
`9f3d779`); "Read" without a count in one-to-one chats (urguide `c1f51b7`); Shift+Enter
for a new line (yux `facdc08`); stepping through photos in the viewer (ToRoPaPa `c396ea3`
would replace the viewer, so it was left out).

## LINE gateway note

Since about 18 November 2026, LINE's encrypted gateway `https://gf.line.naver.jp/enc`
returns empty 404s (see [linejs #280](https://github.com/evex-dev/linejs/issues/280)).
#12 already defaults to the plain LEGY endpoints (`/S4`, `/SYNC4` on
`legy.line-apps.com`, still HTTPS). `LINE_GTK_LEGY_ENCRYPTED=auto|true` switches back if
LINE fixes it. Letter Sealing message encryption is independent of this setting.

## Verification at fork time

- `cargo clippy --all-targets --all-features -- -D warnings`: clean.
- Rust tests: 249 passed, 38 ignored. Display fixtures and the live translation test are
  ignored by default. (192 before the fork ports.)
- `deno task --config protocol/deno.json check` (fmt, lint, type check, tests): 454 passed.
  #12 reports 390; the 5 removed food-poll tests, the video fix and the fork ports bring
  it to 454 (387 before the fork ports).
- The Ubuntu 24.04 tarball starts in a clean `ubuntu:24.04` container that has only the
  runtime packages from `packaging/ubuntu/INSTALL.md` installed.
- Used day to day on Ubuntu 24.04 for QR login, chat, and translation through LTEngine.
  The live translation test passes against LibreTranslate v1.9.6.

## Known limits

- QR login registers as an Android secondary device. A QR re-scan may be needed to fetch
  E2EE keys after upgrading from another build.
- The message cache is stored in plaintext unless a Secret Service provider and
  `secret-tool` (libsecret-tools) are available.
- Automatic sign-in at startup is off by default.
- #12 migrates the cache and settings format, so back up `~/.local/share/line-gtk`
  before switching from an older build.

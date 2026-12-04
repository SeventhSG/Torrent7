# Torrent7 1.0.0, the Rust rewrite

Working notes for the `rust-rewrite` branch. Delete before the release is tagged.

## Decisions

- Engine: libtorrent (rasterbar), static, through our own small `cxx` bridge. librqbit was
  checked and dropped: no v2-only torrents, web seeds or protocol encryption.
- Interface: Slint, with its built-in tray element.
- The C# tree stays until the Rust port passes the ported checks.

## Must not break for people on 0.2.0

- Installer AppId, `Torrent7.exe`, install folder
- Data folder (`%AppData%\Torrent7`, `~/.config/torrent7`, portable `Torrent7-data`)
- `settings.json`, `session.json`, `torrents/`
- Single-instance pipe `torrent7-<user>`
- MonoTorrent resume data does not carry over: one recheck after updating. Say so.

## Port checklist

- [x] Formatting, input recognition, queue, schedule, settings, session, safety lists
- [x] libtorrent builds and links (2.1.3, Windows x64; Linux still to prove in CI)
- [x] Engine: add (file, magnet, hash, URL), remove, pause, resume, recheck, move
- [x] File selection and priorities, download in order, per torrent and global limits
- [x] Queue, seed ratio, slow mode, tracker boost (never on private torrents)
- [x] Encryption setting, DHT, LPD, UPnP, NAT-PMP, web seeds
- [x] Loopback download tests (v1, hybrid, v2, encrypted, web seed, upgrade)
- [x] Speed test, update check, virus scan, VirusTotal (logic; the real internet calls are untried)
- [x] Window: table, details, piece map, graph (screenshotted; sorting and dragging untried by hand)
- [x] Add dialog, remove dialog, settings, speed test page, create torrent (screenshotted, not clicked through)
- [ ] Tray (written, never shown yet): live speeds, pause or resume all, slow mode, add from clipboard, recent downloads
- [ ] (written, untried) Clipboard pickup, watch folder, single instance, magnet and .torrent registration
- [ ] (written, untried) Portable mode, notifications, keyboard shortcuts, UI state kept between runs
- [ ] Motion: short, runs once, nothing animating while idle

## Release gate

- [ ] Idle CPU, memory and startup measured against 0.2.0 (see memory notes)
- [ ] Dependency, secret, defaults and diff reviews
- [ ] Slint licence attribution in the app and README
- [ ] CI: win-x64, linux-x64, linux-arm64, installer
- [ ] README rewritten; Ozan confirms before the tag is pushed

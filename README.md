<div align="center">

<img src="assets/icon-512.png" alt="Torrent7" width="104">

# Torrent7

### Paste a link, get the file. Now rebuilt from the ground up in Rust.

A free, open source torrent client for Windows and Linux, with a speed test and an autotuner built in.

[![Build](https://img.shields.io/github/actions/workflow/status/SeventhSG/Torrent7/build.yml?branch=main&label=build&style=flat-square&color=CE6233&labelColor=17181B)](https://github.com/SeventhSG/Torrent7/actions/workflows/build.yml)
[![Release](https://img.shields.io/github/v/release/SeventhSG/Torrent7?style=flat-square&color=CE6233&labelColor=17181B)](https://github.com/SeventhSG/Torrent7/releases/latest)
[![License](https://img.shields.io/github/license/SeventhSG/Torrent7?style=flat-square&color=CE6233&labelColor=17181B)](LICENSE)
[![Windows and Linux](https://img.shields.io/badge/Windows%20%7C%20Linux-x64%20%7C%20arm64-CE6233?style=flat-square&labelColor=17181B)](#requirements)

**[Download](https://github.com/SeventhSG/Torrent7/releases/latest)** &nbsp;&nbsp; [What is new](#new-in-10) &nbsp;&nbsp; [Get started](#get-started-in-a-minute) &nbsp;&nbsp; [Build it](#build-it-yourself)

<br>

<img src="assets/screens/main.png" alt="Torrent7 downloading: the transfer table, live speeds with a graph, and the piece map of the selected torrent" width="100%">

</div>

## New in 1.0

Torrent7 Rust is a full rewrite. Same job, same settings and torrent list, a new engine and a new face.

- **A new engine.** [libtorrent](https://libtorrent.org), the one inside qBittorrent and Deluge.
- **A new interface** in graphite and rust, with names in every script drawn properly.
- **Control from the tray** without opening the window.
- **Create torrents** from any file or folder and seed them straight away.
- **When everything has finished:** quit, sleep or shut down, with a minute to change your mind.
- **One program, nothing else to install.** No .NET, no Visual C++ runtime.

### Light on your PC

| Idle, with an empty list | 0.2.0 | 1.0 |
| --- | --- | --- |
| Memory (working set) | 167 to 175 MB | about 32 MB |
| Private memory | about 152 MB | about 10 MB |
| Threads | 63 | 16 to 18 |

Measured on one Windows 11 PC. The 1.0 runs had DHT and outside networking switched off, so expect
somewhat higher figures in everyday use.

## A closer look

<table>
<tr>
<td width="50%"><img src="assets/screens/add.png" alt="The add dialog warning about a program posing as a video"></td>
<td width="50%"><img src="assets/screens/files.png" alt="Choosing files and their priority"></td>
</tr>
<tr>
<td><b>It warns you first.</b> A program dressed up as a video is called out before it is on your disk.</td>
<td><b>Take only what you want.</b> Untick files or raise their priority, before or during a download.</td>
</tr>
<tr>
<td><img src="assets/screens/settings.png" alt="The settings page"></td>
<td><img src="assets/screens/create.png" alt="The create a torrent dialog"></td>
</tr>
<tr>
<td><b>Settings in plain words,</b> each with a line saying what it changes.</td>
<td><b>Share your own files.</b> Make a .torrent and start seeding it in one step.</td>
</tr>
</table>

<sub>Screenshots show the app moving sample data between two copies on one machine, with DHT off.</sub>

## Get started in a minute

1. **Windows:** download `Torrent7-Setup-x.y.z.exe` from [Releases](https://github.com/SeventhSG/Torrent7/releases/latest) and run it. Prefer no installer? The `win-x64.zip` holds the same app as a single exe.
2. **Linux:** see [Install on Linux](#install-on-linux) below.
3. **Press Ctrl+V** with a magnet link copied, drop a `.torrent` file anywhere on the window, or use **Add**.
4. Pick where it goes and which files you want, then press **Add**.

### Keyboard

| Keys | Does |
| --- | --- |
| Ctrl+V | Add whatever magnet links or torrent links are on the clipboard |
| Ctrl+O | Open .torrent files |
| Ctrl+L | Add a magnet link or web link |
| Space | Pause or resume the selected torrents |
| Delete | Remove the selected torrents (asks first) |
| Ctrl+Enter | Open the folder of the selected torrent |
| Ctrl+F | Search; Esc clears it |

Want it to open magnet links from your browser? **Settings, This computer, Register.** It only
writes to your own user account, and **Undo** takes it back.

### Updating

Torrent7 checks GitHub for a new version when it starts. When there is one, the status bar says so
and opens the release page. Run the new setup over the old one: it says it is updating, and keeps
your torrents and settings.

**Coming from 0.2.0:** your list, settings and files carry over. Each torrent is checked once on
the first start, because the new engine cannot read the old engine's progress files. Nothing is
downloaded again that is already on disk.

### Install on Linux

```bash
# Pick linux-x64, or linux-arm64 for a Raspberry Pi or other ARM machine.
mkdir -p ~/.local/opt/torrent7
tar -xzf Torrent7-*-linux-x64.tar.gz -C ~/.local/opt/torrent7
~/.local/opt/torrent7/Torrent7
```

Then open **Settings, This computer, Register**: Torrent7 shows up in your app menu and opens
magnet links from your browser. To update, extract the new version over the same folder.
For virus scans of finished downloads, install ClamAV (`sudo apt install clamav` on Debian and Ubuntu).

### Requirements

- Windows 10 or 11, x64
- A 64 bit Linux desktop, x64 or arm64, as new as Ubuntu 22.04, with GTK 3 and fontconfig
- Nothing else. There is no runtime to install.

The Linux builds are compiled and tested automatically, but have not yet been tried by hand on a real desktop.
Please [open an issue](https://github.com/SeventhSG/Torrent7/issues) if something is off.

### "Windows protected your PC"

Torrent7 is not code signed yet, so SmartScreen shows a blue warning the first time. Press
**More info**, then **Run anyway**. Every release is built in the open by
[GitHub Actions](https://github.com/SeventhSG/Torrent7/actions) from the tagged commit, so you can see
exactly what you are running.

## What it does

Everything a torrent client should do, without the clutter:

- **Any torrent:** magnet links, bare info hashes, `.torrent` files, links to `.torrent` files on the web, v1, v2 and hybrid torrents.
- **Choose the files.** Untick what you do not want before it starts, or later from the Files tab. Magnet links get their file list first, so you can choose there too.
- **A real table.** Sort by any column, drag columns to reorder them, resize them, and right click a header to choose which ones show. It all sticks between runs, along with the window and the details panel.
- **Select several and act on all of them.** Pause, resume, check, copy magnet links or remove in one go.
- **Pause, resume, move, check again, remove.** Moving keeps going from the new place. Removing asks first, and deleting the files is a separate, red choice.
- **Limits:** a global download and upload limit, a per torrent limit, and how many downloads run at once. The rest wait in the queue.
- **Seeding rules:** stop at a share ratio, or keep going.
- **Picks up where it left off.** Close it, restart the PC, pull the plug: it remembers every torrent and how far each one got.

And the parts most clients leave out:

| Feature | What it does |
| --- | --- |
| **Control from the tray** | Hover for live speeds. Right click to pause or resume everything, switch slow mode, add from the clipboard or open a recent download. A dot on the icon means data is moving, pause bars mean slow mode. |
| **Create torrents** | Make a `.torrent` from a file or folder and start seeding it. |
| **When everything has finished** | Quit, sleep or shut down, with a minute to change your mind. |
| **Safety checks** | A warning for programs, a louder one for programs posing as videos or documents, and a virus scan of finished downloads. |
| **Speed test** | Measures your line against Cloudflare's speed test servers, with your torrents held back so they do not skew it. |
| **Tune to my line** | Turns the result into settings: an upload cap at 80% of your uplink, which is what keeps downloads fast, and connection counts sized to your speed. One click. |
| **Tracker boost** | Adds well run public trackers to public torrents, so they find more peers sooner. The list refreshes daily. Private torrents are never touched. |
| **Slow mode** | A second pair of limits for when someone else needs the line. One click, or on a daily schedule (22:00 to 07:00 works too). |
| **Download in order** | Fetches a file front to back, so a video can start playing before it finishes. |
| **Clipboard pickup** | Copy a magnet link anywhere, switch to Torrent7, and it offers to add it. |
| **Watch folder** | `.torrent` files saved into a folder you pick are added on their own. |
| **Not enough space?** | The add dialog tells you before you start, not after an hour. |
| **Piece map** | The General tab shows which parts of a torrent are on disk, so a stalled download shows where it is stuck. |
| **Live speed graph** | Download and upload for the last two minutes, in the sidebar. |
| **Real client names** | The Peers tab names the program on the other end, such as qBittorrent 5.0.4 or Transmission 4.0.6, instead of a raw peer id. |
| **Portable mode** | Put an empty file named `portable` next to Torrent7 and it keeps everything in a folder beside itself. Run it from a USB stick. |

It sits in the tray when you close the window, so downloads carry on. Quit from the tray menu.

---

## For the nerds

Everything below is how it works. None of it is needed to use Torrent7.

### Shape

```
crates/core/    Formatting, settings, session, schedule, safety lists. No engine, no UI.
crates/engine/  libtorrent through a small C++ bridge, plus the queue, ratios and saving.
crates/net/     .torrent downloads, tracker list, update check, speed test, virus scan.
crates/app/     The window and the tray, built with Slint.
build/          make-assets.py draws the icons, notices.py collects third party licences.
```

### Why it is fast

- **[libtorrent](https://libtorrent.org)** does the transfers: the engine behind qBittorrent and Deluge.
- **Nothing is polled that can be pushed.** The engine reports only the torrents that changed, and
  the window redraws only the rows that changed. Hidden in the tray, it updates only the tray.
- **Many connections, opened quickly,** and the speed test sizes them to your line.
- **Upload capped below the line.** A saturated uplink queues the acknowledgements that every
  download depends on. Capping at 80% of the measured uplink keeps that room.
- **More sources.** DHT, peer exchange, local peer discovery, UPnP and NAT-PMP port forwarding,
  web seeds, and tracker boost for public torrents.
- **A queue.** Five downloads at full speed finish sooner than fifty at a crawl.

### Where it keeps things

| | Windows | Linux |
| --- | --- | --- |
| Settings, session, log | `%AppData%\Torrent7` | `~/.config/torrent7` |
| Portable mode | `Torrent7-data` beside the program | the same |

`torrent7.log` in that folder is the first place to look when something stops.

### Build it yourself

Needs Rust (stable) and [vcpkg](https://github.com/microsoft/vcpkg).

```powershell
vcpkg install libtorrent[core]:x64-windows-static     # x64-linux or arm64-linux there
$env:T7_VCPKG = "C:\path\to\vcpkg"
cargo test --workspace                                 # includes real transfers over 127.0.0.1
cargo run -p torrent7 --release
```

On Linux, install the packages listed in [the build workflow](.github/workflows/build.yml) first.

## Use it legally

Torrent7 is a tool for sharing files you have the right to share: Linux distributions, open
source software, Creative Commons films and music, your own work. Downloading copyrighted
material without permission is illegal in most places.

## License

[MIT](LICENSE). Made by [SeventhSG](https://github.com/SeventhSG).

Built on [libtorrent](https://libtorrent.org), [OpenSSL](https://openssl.org), [Boost](https://boost.org) and [Slint](https://slint.dev).
Icons from [Tabler Icons](https://tabler.io/icons) (MIT). Full texts are in `THIRD-PARTY-NOTICES.txt` in every download.

<a href="https://slint.dev"><img alt="Made with Slint" src="https://raw.githubusercontent.com/slint-ui/slint/master/logo/MadeWithSlint-logo-whitebg.png" width="160"></a>

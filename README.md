<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/brand/logo-horizontal-dark.svg">
    <img src="assets/brand/logo-horizontal.svg" height="96" alt="Camel">
  </picture>
</p>

<p align="center"><b>A Mac-style notch bar and dock for Windows.</b></p>

<p align="center">
  <a href="https://github.com/Hytam-Tech/Camel/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/Hytam-Tech/Camel?color=0a84ff"></a>
  <a href="LICENSE"><img alt="MIT license" src="https://img.shields.io/github/license/Hytam-Tech/Camel?color=30d158"></a>
  <img alt="Windows 10 and 11" src="https://img.shields.io/badge/Windows-10%20%7C%2011-555">
  <img alt="Rust, edition 2024" src="https://img.shields.io/badge/Rust-2024-ff9f0a">
</p>

<p align="center">
  <a href="#install">Install</a> ·
  <a href="#features">Features</a> ·
  <a href="#dock">Dock</a> ·
  <a href="#spotlight-commands">Spotlight</a> ·
  <a href="#plugins">Plugins</a> ·
  <a href="#privacy-and-security">Privacy</a> ·
  <a href="#build-from-source">Build</a> ·
  <a href="#contributing">Contributing</a>
</p>

<p align="center">
  <a href="assets/media/camel-demo.mp4"><img src="assets/media/camel-demo.gif" width="800" alt="Camel demo: the notch opens into now playing with lyrics, clipboard history and Spotlight, then the dock magnifies under the pointer."></a>
  <br>
  <sub><a href="assets/media/camel-demo.mp4">Watch with sound</a> (24 s). An animated recreation with sample content, not a screen recording.</sub>
</p>

Camel sits at the top center of your screen as a small black pill, hugging the edge with the flared corners of a real
notch, like the MacBook notch and Dynamic Island. Hover it and it springs open into a compact control center: now playing
with synced lyrics, per-app volume, clock, focus timer, file shelf, clipboard history, an app manager and a
Spotlight-style launcher. It can also replace the Windows taskbar with a [dock](#dock) that magnifies on hover.

- **Small and quiet.** One executable of about 17 MB, written in Rust with [GPUI](https://github.com/zed-industries/zed/tree/main/crates/gpui) and [GPUI Kit](https://gpui-kit.com) (DirectX
  backend). It trims its own memory when idle and hides while a fullscreen game or presentation is running.
- **Private by default.** Clipboard history stays in memory. The only automatic network requests are lyrics, update checks,
  the weather and the dock calendar's holiday list. See [Privacy and security](#privacy-and-security).
- **Open source.** MIT licensed, with tests for the logic and for the layout rules.

## Install

1. Download `camel.exe` from the [latest release](https://github.com/Hytam-Tech/Camel/releases/latest) and put it anywhere.
2. Run it. Windows asks for administrator rights once (see [Administrator rights](#administrator-rights)).

Windows 10 or 11 is required. The executable is not code-signed, so SmartScreen may warn on the first run. To check that
the file is the one that was released, compare its hash with the `camel.exe.sha256` file from the same release:

```powershell
(Get-FileHash .\camel.exe -Algorithm SHA256).Hash.ToLower()
```

Camel updates itself when you ask it to (see [Updates](#details)). To uninstall, quit Camel from the tray menu and delete
`camel.exe` and the `%APPDATA%\Camel` folder. If you turned on **Start with Windows**, switch it off first, or remove the
task with `schtasks /Delete /TN Camel /F`.

## Using Camel

- **Hover** the pill to open it. Move away to close it. With **Hover to expand** off, click it instead.
- The tab bar has four groups. A closed group is one icon; click it and it opens to show its pages, with the page you are on
  named beside its icon:
  - **Media**: Now playing, Mixer, Plugins
  - **Time**: Clock, Timer, Tasks
  - **Work**: Shelf, Clipboard, Agents
  - **System**: Controls, Stats, Apps
- **Scroll** over the tab row to step through all the pages.
- **Scroll sideways** on the media page to skip tracks. **Middle-click** toggles play and pause.
- **Alt+Space** opens Spotlight. **Alt+Shift+V** opens the clipboard list. With the dock on, the **Windows key** opens
  Camel's [Start menu](#start-menu).
- **Gear icon** opens settings. Quit lives there and in the tray menu.

Settings are saved to `%APPDATA%\Camel\settings.json`. Everything is on by default except **Start with Windows**, **Replace the taskbar** and **CPU and RAM in the notch**. The Settings
page has four groups, chosen with the chips at the top:

| Group | Setting | Effect |
|---|---|---|
| General | Start with Windows | Starts Camel when you sign in. |
|  | Hover to expand | Opens the notch on hover instead of on click. |
|  | Always on top | Keeps the notch above other windows. |
|  | Hide on fullscreen | Hides the notch while a fullscreen app is running. |
|  | Spotlight (Alt+Space) | Enables the launcher and its hotkey. |
|  | Check for updates | Looks for a newer release shortly after start and then daily. |
|  | Replace the taskbar | Hides the Windows taskbar and shows Camel's dock instead. Off by default. See [Dock](#dock). |
| Media and data | Synced lyrics | Fetches lyrics for the current track. |
|  | Weather | Temperature in the closed notch and the weather card on the Controls page. |
|  | Clipboard history | Records what you copy and enables **Alt+Shift+V**. Off means Camel never reads the clipboard. |
|  | Claude Code sessions | Lists your Claude Code sessions on the Agents page, tells you when one is done or needs you, and draws the heatmap of AI use per day. Reads the session files of Claude Code, Codex and Gemini CLI on this PC; see [Privacy and security](#privacy-and-security). |
|  | Download alerts | Shows a green arrow in the closed notch while a browser download arrives and a notice when it is done. It watches the partial files (`.crdownload`, `.part`) that Chrome, Edge and Firefox keep in your Downloads folder, and reads only their names and sizes. |
|  | Plugins | Runs the plugins in `%APPDATA%\Camel\plugins`. See [Plugins](#plugins). |
| Alerts | Privacy indicators | Shows dots while a microphone or camera is in use. |
|  | Volume HUD | Shows a bar when the master volume or mute changes. |
|  | Caps Lock and language | Shows a notice when Caps Lock or the keyboard language changes. |
|  | Network and audio alerts | Shows a notice when the internet drops or returns and when the default audio output changes (headphones, Bluetooth speakers). |
|  | CPU and RAM in the notch | Shows the processor and memory use as two small lines beside the cover in the closed notch, which gets a little wider. Off by default. |
| Dock | Dock on | The same switch as **Replace the taskbar**: turn it off to get the taskbar back. |
|  | Camel Start menu | The Start button and the Windows key open Camel's [Start menu](#start-menu). Off gives both back to Windows' own. |
|  | Auto-hide the dock | Hides the dock until the pointer reaches the bottom edge of the screen. Off by default. |
|  | Volume, Battery, Network, Tray icons, Now playing, Weather, CPU and RAM | Which status items the dock shows. CPU and RAM is off by default. |
|  | Icon size | Small, medium or large dock icons. |

## Features

| Feature | What it does |
|---|---|
| **Now playing** | Title, artist, album art, seek bar and transport controls for any app that uses Windows media controls (Spotify, browsers, players), with synced lyrics from [lrclib.net](https://lrclib.net) in a scrolling, Spotify-style view. |
| **Shelf** | Drag files onto the notch to park them, click to open, right-click to remove. |
| **Agents** | The Claude Code sessions of the last two hours: project, title, and whether each is working, needs you or is done. Click a row, or its notification in the dock, to bring forward the terminal or editor the session runs in; a session that has ended opens its folder instead. A line at the bottom adds up the tokens Claude Code used today (input without the cached re-reads, and output; sub-agents are not counted). A toast tells you when a working session finishes or stops to ask. The state is a guess from the last transcript entry, so a long-running tool can show as "Needs you". Below the sessions, a heatmap shows the last 31 weeks, one cell per day: the colour is the AI you used most that day (Claude orange, OpenAI green, Gemini blue, any other purple) and the strength is how much, in four steps relative to your other days. Hover a day for the tokens of each AI. It counts Claude Code (sub-agents included), Codex and Gemini CLI, and goes by the model name, so a tool pointed at another provider gets that provider's colour. |
| **Clipboard history** | The last 200 things you copied, text and pictures, with a search field. **Alt+Shift+V** opens it from anywhere. Click a row, or press Enter or Ctrl+1 to Ctrl+9, to paste it into the app you were in; right-click to remove, hover to pin. Passwords, keys and card numbers are hidden in the list. Hover a picture and click **Text** to copy the text in it, read by the OCR that comes with Windows (on this PC, nothing is sent; it needs an OCR language pack for your language). Kept in memory only. |
| **Clock** | Time, date and the whole month, with today marked. It follows the Windows 12 or 24-hour setting. The notch grows by 14 px in months that need six rows. |
| **Focus timer** | A countdown with a progress ring and a length you set yourself, from 1 second to 3 hours. The time left shows in the closed pill, with a ring beside it. Optional rounds run focus and breaks on their own. |
| **Mixer** | A channel mixer in the style of Elgato Wave Link: playing apps are grouped into System, Music, Browser, Voice and Game channels, each with a fader, a level meter and a mute button, plus a master strip. |
| **Spotlight** | A launcher for apps, files, a calculator, unit conversion, system actions and the web. See [Spotlight commands](#spotlight-commands). |
| **Volume HUD** | A bar with the level shows in the notch when the master volume or mute changes. It stays quiet while the Mixer page is open. |
| **Keep awake** | Stops the screen and sleep from turning off. Switch it on from the tray menu or by typing `awake` in Spotlight. A small sun shows in the closed pill while it is on. Off again every time Camel starts. |
| **Toasts** | A short notice when you copy something, plug in or unplug the charger, or the battery is low. |
| **Privacy dots** | Green and orange dots while a microphone or camera is in use. In the open notch they replace the battery or CPU readout while they show. |
| **Apps** | Installed programs with a search box: uninstall them, clean up leftovers, and switch startup items on or off. |
| **Updates** | Checks GitHub for a newer release and installs it when you ask. |
| **Tasks** | A page with a field to add a reminder or to-do and the list of what is pending; click the circle to tick one off. Also from Spotlight with `remind` and `todo`. A toast and a beep when one is due. |
| **Controls** | One panel in the System group: the weather card on the left, and tiles for Wi-Fi, Bluetooth, microphone mute, sound mute, keep awake and the minimal notch. A lit tile is on; click to flip it. |
| **Stats** | How the PC is doing, in the System group: CPU, memory, disk, network and battery as tiles with a small graph (hover a tile for details), the last minute of CPU and memory, and the programs that use the CPU most. The extra readings (network, disks, processes) are only taken while this page is open. There is no GPU or temperature reading yet. |
| **Weather** | Temperature next to the clock in the closed notch, and a card on the Controls page with the temperature, conditions, humidity and place. On by default; click the card to switch it off, or use `weather` in Spotlight. |
| **Alerts** | Notices for Caps Lock, keyboard language, losing or regaining internet and a new audio output. |
| **Minimal notch** | A tray option that shrinks the closed notch to a thin line, for screens with thick top bezels. |
| **Tray icon** | Keep awake, Minimal notch, Settings and Quit. |

### Details

**Lyrics.** When lyrics are found, a lyrics button appears at the right of the media page. It swaps the player for a
scrolling view: the current line is large and white, the lines around it fade out, and clicking a line jumps there. A music video often starts before its song does: for one, Camel
lines the lyrics up with the video's YouTube subtitles by itself. When the player is a browser, its logo gives way to the platform's
(YouTube, YouTube Music, Spotify, SoundCloud). While a song with synced lyrics plays, the current line also shows in the closed notch, under the clock, and the notch grows to fit it. Names
that YouTube reports (`Artist - Song (Official Video)`, `Artist - Topic`, `ArtistVEVO`) are cleaned and
searched several ways, and a result is only used when its title and length match. A player that reports no timeline (some
browsers) gets an estimated position, counted from the start of the track: click the line you hear to sync it.

**Clipboard history.** Press **Alt+Shift+V** and type to filter; the up and down arrows choose a row, Enter pastes it, Ctrl+1 to
Ctrl+9 paste the rows with those numbers, and Escape or the same shortcut closes the list and returns you to your app. From
an open notch, click the search field first. Camel says so at start if another program already uses the shortcut.
The page shows up to nine rows and scrolls for the rest. A text longer than 20,000 characters is cut.
To paste, Camel puts the item on the clipboard, gives the app you came from the keyboard back and presses Ctrl+V. If that window
is gone or another one is in front, nothing is pressed and a notice tells you to paste yourself. The same happens when the app
runs as administrator and Camel does not, because Windows blocks the key press.
Text that looks like a private key, an access token, a payment card number or a random key or password shows as dots, in the list, in
notices and in Spotlight. Hover the row and click **Show** to read it; pasting always gives the original, and search only finds it by its
label (`password`, `token`). This is a guess: a short or plain-word password looks like any other text and is shown.
Hover a row to pin it (up to six): a pinned item stays on top and survives new copies and Clear.
A picture shows a thumbnail, its size and how much memory it takes. Pictures are kept as compressed PNG, 24 MB at most in
total, and the oldest go first. Nothing is saved to disk, and anything a password manager marks as sensitive, or an
app asks Windows to keep out of the clipboard history, is skipped.

**Tasks.** On the Tasks page type into the field and press Enter, or type `remind` or `todo` in Spotlight, then an optional time and the text: `remind 15m stretch`,
`remind 17:30 call mom` (or `5pm`), `remind every 45m drink water` (repeats, at most once a minute) or just `todo buy milk`
for an item without a time. When one is due it shows as a toast for ten seconds with a beep, and `snooze` asks again in ten
minutes. `todo` in Spotlight lists what is pending, and Enter on a row ticks it off; on the page, click the circle. They are saved in `%APPDATA%\Camel\reminders.json`,
so they survive a restart. A time like `10:30` means the clock; write `10m30s` for a duration.

**Focus timer.** Click the time and type `30` or `25:30`, use the − and + buttons (5 minutes, or 1 with Shift), scroll over
the timer (1 minute per notch), or pick 15, 25 or 45. It is locked while it runs, and you get a beep and a notice when the
session ends. The **Rounds** chip next to the time turns on focus and break rounds: when a focus session ends a 5 minute
break starts by itself, then focus again, and after the fourth focus session a 15 minute break. The ring turns green during
breaks and the label shows where you are in the cycle.

**Now playing.** When several players are open, hover the album art to see which one is shown and click it to switch.

**Mixer.** Apps are placed in a channel by a list of well-known names kept as data in `assets/mixer-apps.json` (Spotify and VLC in
Music, browsers in Browser, Discord and Teams in Voice, system sounds in System); everything else lands in Game, and a short
list of helpers is hidden. An app with many audio sessions, such as a browser with helper processes, shows once. The mixer
follows the default output: when it changes, the mixer is made again for the new one. Drag an app's name under a strip onto
another strip to move it; Camel remembers the choice by app name. A channel's fader sets the volume of every app in it, and
its mute button mutes them all. It uses the same per-app volume Windows' own volume mixer uses, so levels you set stay when
Camel closes. It does not create virtual audio devices, because that needs a driver.

**Mix to (experimental).** Settings, Media and data, *Mix to* plays the sound of every app through an output of your choice
without any driver. Camel captures each playing app with the Windows process loopback API, mixes the captures and plays the mix
on the chosen output. For this, make an output nobody listens to (an unplugged second jack, say) the Windows default, and pick
your headphones in *Mix to*; the apps play to the default, and Camel plays the same sound on your headphones. The Mixer's
faders keep working because they set the volume of the apps themselves. It adds about 30 ms of delay and mixes everything in one
stream, so there is no per-channel processing yet. A green dot means it is running, orange that the chosen output is also the
default (nothing is routed), red that it could not open the output. Needs Windows 10 build 20348 or newer.

**Weather.** The location comes from Windows (Settings, Privacy, Location, which must allow desktop apps) and is rounded
to two decimals before it is sent. If Windows gives none, the weather card says "No location"; type `city` and a name in
Spotlight to use that instead. The place shown is the time zone's city, such as Jakarta, and the reading refreshes every
20 minutes. Temperatures are in °C.

**Controls.** Wi-Fi and Bluetooth are switched through the Windows radio settings, the same as the Quick Settings tiles. A PC
without that radio (many desktops have no Wi-Fi) shows the tile as "Not available". Switching Wi-Fi or Bluetooth off cuts
whatever is using it, so a Bluetooth mouse or headphones disconnect.

**Alerts.** The Caps Lock and language notice is checked every quarter second. The language is the keyboard layout of the
window you are typing in, so switching to an app with another layout shows it too. The connection and audio output checks
run every five seconds. Each group has its own switch in Settings.

**Apps.** Programs are read from the registry. Hover a row to uninstall it (its own uninstaller runs, with the usual admin
prompt) or open its install folder. When the uninstaller finishes, Camel looks for leftover folders and offers to move them
to the Recycle Bin. The **Startup** view lists what Task Manager lists (Run keys, 32-bit Run keys and both Startup folders)
and lets you switch each item off and on. Machine-wide items need Camel to run as administrator and show "Admin" instead of
a switch when it does not.

**Updates.** Camel checks GitHub shortly after it starts and then once a day, and tells you when a newer release exists. It
never installs on its own: press **Update** in Settings (next to Quit) or type `update` in Spotlight. The download must match
the SHA-256 published with the release, the old copy is kept aside until the new one has started, and Camel restarts into
it. The version number sits next to Quit; click it to check now. Turn **Check for updates** off in Settings and Camel makes
no update request unless you ask.

### Dock

With **Settings › General › Replace the taskbar** on, the Windows taskbar is hidden on every screen and a dock floats at
the bottom centre of the main screen. Maximized windows stop above it. It holds:

- **Start** (opens Camel's [Start menu](#start-menu), or Windows' own when that is switched off), then the pinned programs and the running windows, each with its icon. A dot
  under an icon means it is running; a longer bar in the accent colour means it is the window in front. Store apps get
  their own icon and are grouped by app. Icons grow under the pointer, as on macOS.
- **Hover** an icon for the program's name above it, and a running program for live previews of its windows too: click one to bring it forward, or close it from there.
- **Click** starts a pinned program, brings its window forward, minimizes it when it is already in front, and steps
  through its windows when it has several. **Middle-click** opens another window. **Drag** a pinned icon onto another
  to reorder the pins. **Right-click** pins or unpins it, opens a new window, opens the file location, runs it as
  administrator (Windows asks with its own prompt; Camel's rights are never handed on), closes its windows,
  or ends the task (not offered for protected Windows processes).
- Minimizing a window from the dock shrinks it into its icon, and restoring it, from the icon or a preview, grows it back
  out. The window itself is only minimized or restored the ordinary way; what moves is a picture of it. Windows' **Animation
  effects** switch turns this off. A window minimized with its own button, or by a program, keeps Windows' animation, and
  starting a program has none.
- A status cluster: tray icons (`^`); now playing with previous, play and next; the weather; CPU and RAM; the network;
  the volume (scroll over it to change it); the battery; system; notifications; the clock; and the show-desktop sliver at
  the far end.

A click on a status item opens one of Camel's own panels above the dock instead of a Windows one. One is open at a time;
Escape, a second click or a click elsewhere closes it.

| Panel | Opened by | What it shows |
|---|---|---|
| Calendar | The clock | The time and a month to page through, with today marked. Indonesia's public holidays and joint holidays (cuti bersama) are red and named under the month; pointing at a day marks its name. The clock format and the first day of the week follow Windows. |
| Notifications | The bell, with a count of new ones | Camel's own notices: downloads, updates, timers, reminders, Claude Code sessions, battery, network and audio alerts, plugins. The last 50, in memory only; **Clear all** empties it. Notices from Windows and other programs are not shown. Copied text and Caps Lock notices are left out. |
| Sound | The volume | The master volume and mute, the outputs with the default one marked, and a volume and mute for each app that plays. |
| Network | The network | Switches for Wi-Fi and Bluetooth, the battery of connected Bluetooth devices, and the Wi-Fi networks in range with their signal. It joins networks Windows has a saved profile for, and disconnects. |
| System | The weather, the battery or the system button | Weather, battery, CPU, memory, drives, disk activity, download and upload speed. |
| Tray icons | `^` | The tray icons of all programs, Camel's own included, with their tooltips. Left, right and double clicks are passed on to them, except to other programs that run as administrator. |

Limits set by Windows:

- **Tray icons:** Windows has no way to list them. While the dock is on with **Tray icons** switched on, Camel puts a hidden
  window in front of the taskbar's that receives the programs' icons, and passes every message on to Explorer. When that
  starts, all programs are asked once to add their icons again, as after a restart of Explorer; a program that does not
  answer shows up when it next changes its icon. If Camel stops or crashes, programs reach Explorer directly again. Icons
  of programs that run as administrator are shown but do not respond, because any program could add an icon in their name
  and have Camel pass clicks on to them. Windows' own network, volume and battery icons may be
  missing; the dock has panels for those.
- **Default output:** Windows has no public way to change it, so the Sound panel only shows which one it is.
- **Wi-Fi:** Camel never asks for or stores a password. Join a new network once in Windows, and Camel can connect to it from
  then on. Recent versions of Windows 11 list networks only while Location access for desktop apps is on.

**Settings › Dock** sets the icon size (small, medium, large), auto-hide (the dock slides away until the pointer
reaches the bottom edge, and maximized windows use the whole screen), and a switch for each status item, tray icons
included. CPU and RAM are off by default; the weather also needs **Weather** on.

Pins are saved to `%APPDATA%\Camel\dock.json`. The dock hides for full-screen apps when **Hide on fullscreen** is on.
Programs are started as you, without Camel's administrator rights.

**Getting the taskbar back.** Before hiding it, Camel saves the taskbar's auto-hide setting to
`%APPDATA%\Camel\taskbar-state`, and puts it back when you switch the dock off, when Camel quits or crashes, when
Windows signs out, and when Camel is ended from Task Manager (a small second `camel.exe --watch-taskbar` process waits
for that). If the taskbar ever stays hidden anyway (both processes were ended, or the PC lost power), starting Camel
with the dock off brings it back, and so does:

```powershell
camel.exe --restore-taskbar
```

As a last resort, restart Explorer and switch off **Automatically hide the taskbar** in the Windows taskbar settings.

The dock does not show jump lists, sits on the main screen only, and has no keyboard navigation of its
own. A suspended Store app's window has no app id to read, so it shows as a plain window until it runs again.

### Start menu

With the dock on, the Start button and the **Windows key** open Camel's own Start menu. Type right away: it is the same
search as Alt+Space, with the [same commands](#spotlight-commands) and more rows. Before you type, it shows your pinned
apps, the ones you used last, and everything Windows lists under All apps, Store apps included. The power button at the
bottom locks, sleeps, signs out, restarts or shuts down; the last three ask for a second click.

| Key or click | Does |
|---|---|
| Arrows, Enter | Choose and open. While you type, left and right move in the text. |
| Ctrl+Shift+Enter | Runs the chosen program as administrator; Windows asks with its own prompt. |
| Esc, the Windows key, or a click elsewhere | Closes it. Esc and the Windows key put you back in the window you were in. |
| Right-click an app | Pin to Start or to the dock, open the file location, run as administrator, uninstall (on Camel's Apps page, or in the Windows settings for a Store app). |

The first pins are a few Windows apps; Camel cannot read the ones from Windows' own Start menu. Pins and how often each app
was opened are saved to `%APPDATA%\Camel\start.json`.

**The Windows key.** Only a press on its own opens the menu. Combinations such as Win+E, Win+D, Win+L, Win+V and Win+Shift+S
go to Windows as always, because Camel holds no key back: when the key comes up alone, it adds a press of a key that does
not exist, which makes Windows leave its own menu shut. If a program that runs as administrator is in front and Camel does
not, Windows does not let Camel see the key, and its own Start menu opens.

## Spotlight commands

Type a few letters and press Enter. Actions that can lose work show a red row and need a second Enter. Anything else you
type searches the installed apps (Store apps too), pages of the Windows settings, and files in Desktop, Documents and
Downloads, and the last row opens a link or searches the web with DuckDuckGo, in a private window when the default browser is Firefox, Zen, Chrome, Edge, Brave, Vivaldi or Opera.

Apps whose name, or a word in it, begins with what you typed come first, and the ones you open often rise. Initials work
too: `vsc` finds Visual Studio Code. The words may come in any order. Typing errors are not corrected.

| Type | Does |
|---|---|
| `lock`, `sleep` | Locks the PC, or puts it to sleep. |
| `restart`, `shutdown`, `sign out` | Restarts, shuts down or signs out, after a second Enter. |
| `awake`, `caffeine` | Turns keep awake on or off. |
| `timer 10m`, `focus 1h30m`, `timer 25` | Starts the focus timer at that length. Accepts `10m`, `90s`, `1h30m`, `25`, `25:30`. |
| `remind 15m stretch`, `remind every 45m drink water`, `todo buy milk` | Adds a reminder or a to-do. `todo` lists them and Enter ticks one off, `snooze` repeats the last one in 10 minutes. |
| `100 usd to idr`, `$50 in rupiah`, `rp 1.500.000 to usd`, `2jt idr usd` | Converts money. `100 usd` alone converts to your region's currency. Amounts may be written 15.000, 1,5 or 1.234,56, with `k`, `rb` or `jt` after them. About 30 currencies from the European Central Bank, updated daily. Enter copies the result. |
| `time tokyo`, `time in new york` | The time in another city, with the gap from here. About 40 cities; daylight saving comes from Windows. Enter copies it. |
| `until 25 dec`, `days until 2026-12-25` | The days left to a date. Enter copies it. |
| `weather`, `city bandung` | Switches the weather on or off, or uses a city instead of the Windows location. |
| `diagnostics` | Copies a plain text report of the default output, every audio session with its channel and level, and how many apps you moved, for a bug report. |
| `update`, `version` | Checks for a newer version, or installs the one that was found. |
| `mute`, `mic` | Mutes or unmutes the speakers (the volume HUD shows it) or the default microphone. |
| `clip`, `clip invoice` | Lists the last texts you copied, or the ones that contain the word. Enter copies the one you pick again. Likely secrets are hidden. |
| `qr https://example.com` | Puts a QR code for the text on the clipboard as a picture. Paste it anywhere. |
| `#ff8800`, `rgb(255,136,0)`, `color ff8800` | Converts a colour between hex and rgb, with the hsl value. Enter copies the result. |
| `ocr`, `read text` | Copies the text in the picture on the clipboard (press Win+Shift+S for a screenshot first), read by the OCR that comes with Windows. |
| `note buy milk` | Saves a dated line to `%APPDATA%\Camel\notes.txt`. `notes` opens that file. |
| `kill chrome` | Ends every running program whose name starts with it, after a second Enter. System programs (Explorer, `svchost`, …) and Camel itself are never offered. |
| `5 km in miles`, `100 f to c`, `2 kg to lb` | Converts length, weight, volume, time, speed and temperature. Enter copies the result. |
| `2*(3+4)` | Calculates. Enter copies the result. |

## Plugins

Camel can be extended with small scripts, so a feature that not everyone needs (prayer times, a calendar, a stock price)
does not have to be part of Camel. A plugin is a folder in `%APPDATA%\Camel\plugins` with two files. Restart Camel after
adding one. The **Plugins** page (in the Media group) shows one card for each plugin and opens that folder when there is none.
There are examples in [`examples/plugins`](examples/plugins).

`plugin.json`

```json
{
  "name": "Prayer times",
  "description": "What it does",
  "hosts": ["api.aladhan.com"],
  "interval": 30,
  "config": { "city": "London" }
}
```

`main.rhai`, in [Rhai](https://rhai.rs), a small scripting language:

```rust
fn tick() {
    let t = now();
    pill("It is " + t.hour + ":" + t.minute);          // a line in the closed notch, while no lyric shows
    rows([["Hour", t.hour], ["City", config.city]]);   // lines on the plugin's card
    toast("Hello", "from a plugin");                   // a notice (at most one every 5 seconds)
}
```

`tick()` runs when Camel starts and then every `interval` seconds (at least 5). What a script can call:

| Function | Does |
|---|---|
| `http_get(url)` | Fetches a page as text. Only `https`, only the hosts listed in `plugin.json`, 10 seconds and 1 MB at most. A redirect is followed only when the address it leads to is on the list as well. |
| `json(text)` | Turns JSON text into a value: `json(text).data.items[0]`. |
| `now()` | The local time as a map: `year`, `month`, `day`, `hour`, `minute`, `second`, `weekday` (1 is Monday) and `ts`. |
| `ics(text, from, to)` | Reads a calendar (.ics) text and returns the events between two unix times as a list of maps with `summary`, `start`, `end` (unix seconds) and `all_day`. Repeating events (daily, weekly on chosen days, monthly, yearly, with `INTERVAL`, `COUNT`, `UNTIL` and `EXDATE`) are expanded. Times with a time zone name are read as this PC's time. |
| `fmt_time(ts, format)` | A unix time as local text, for example `fmt_time(e.start, "%a %H:%M")`. |
| `pill(text)` | Text for the closed notch, 80 characters at most. The row is used by lyrics first, so a plugin's text shows when no lyric does. `pill("")` clears it. |
| `rows([[label, value], ...])` | Up to 12 lines for the plugin's card. |
| `toast(title, body)` | A notice, with a limit of one every 5 seconds for each plugin. |
| `store_get(key)`, `store_set(key, value)` | Remembers values between runs, in memory only. They are gone when Camel quits. |
| `config` | The `config` object of `plugin.json`. It cannot be changed, so copy a text before changing it in place. |

Rhai functions cannot see global variables; keep constants inside `tick()` or pass them in.

**Safety.** Camel runs as administrator, so a plugin is boxed in. A script has no way to read or write files, start
programs, touch the clipboard or the registry, or import other scripts, and `eval` is turned off. One call may do only
about a million operations, so an endless loop stops with an error. The network is the only thing outside it, and only
the hosts in `plugin.json` are reachable: the Plugins page shows them as a tooltip over the plugin's name. Still, a plugin
you install can show anything in the notch and contact its hosts, so install plugins from people you trust, and read the
two small files first. Turn **Plugins** off in Settings to stop them all. A script that fails shows its error in red on its card.

## Privacy and security

**Network.** Camel makes these requests:

| Request | When | What it sends |
|---|---|---|
| lrclib.net | **Synced lyrics** is on and a track plays | The artist, track title and duration. |
| www.youtube.com | **Synced lyrics** is on and a music video plays | The artist and title, to find the video, then its subtitles. No account or cookies. |
| api.open-meteo.com | **Weather** is on | Your location rounded to about a kilometre (from Windows location, or geocoded from the city you typed, which sends that city name to geocoding-api.open-meteo.com). |
| calendar.google.com | You open the dock's calendar and the saved holiday list is over a week old or missing | A request for Google's public calendar of holidays in Indonesia, saved to `%APPDATA%\Camel\holidays.ics` so it works offline. Nothing about you is sent. |
| api.frankfurter.dev | You type a money question in Spotlight | A request for the latest exchange rates, kept for six hours. Nothing about you is sent. If it fails, the same request goes to allratestoday.com, which serves the same table. |
| api.github.com and github.com | **Check for updates** is on, or you ask for an update | A request for the latest release of this repository, which reveals your IP address and nothing else of yours. |

Lyrics, weather and update checks can each be switched off, and the exchange rates are only fetched when you type a money question, so with those three off, no money questions and the dock calendar never opened, Camel makes no network requests. The web row in Spotlight only opens your browser when you pick it.

**Local data.** Clipboard history lives in memory and disappears when Camel quits; the secrets it hides on screen are in
that memory too. Turn **Clipboard history** off and
Camel stops reading the clipboard altogether. Settings, notes and the uninstall record live in `%APPDATA%\Camel`.
So does `start.json`: the Start menu's pins, and for each app you opened from it or from Spotlight, how many times and when
last. What you typed is not kept. To hear the Windows key, Camel uses a keyboard hook, only while the dock and **Camel
Start menu** are both on. It remembers one thing, whether the Windows key is down with no other key pressed since, and
records and sends nothing.

**Apps.** The Apps tab reads the registry and the file system on your machine and sends nothing anywhere. Leftover cleanup
only offers folders named exactly like the program (or its install folder) under the usual data locations, never registry
keys, and only moves them to the Recycle Bin when you click **Clean up**. It never offers anything under Windows,
WindowsApps or your own folders (Desktop, Documents, Downloads and the like), nor a folder another installed program still
uses. Camel remembers a finished uninstall in `%APPDATA%\Camel\uninstall.json` until you clean up or dismiss it, so
closing Camel does not lose the list and a failed clean up can be retried. Files that Windows will not release are deleted
for good at the next restart only after a second **Clean up** click. Uninstallers of per-user programs start without
administrator rights.

**Picture text.** The **Text** button on a clipboard picture reads it with the OCR engine of Windows, on this PC. The picture is not sent anywhere.

**Downloads.** Download alerts list the partial files in your Downloads folder to see what is arriving and what finished. Only file names and sizes are read, and nothing is sent anywhere.

**Claude Code sessions.** The Agents page reads the end of the newest `.jsonl` files under `%USERPROFILE%\.claude\projects` (the transcripts Claude Code writes) to see the project folder, the title and the last message type, and adds up the token counts of today's messages. It does not store or send their content, and installs nothing into Claude Code. Turn **Claude Code sessions** off and Camel stops reading them.

**AI use per day.** For the heatmap on the same page, Camel reads all session files of Claude Code (`%USERPROFILE%\.claude\projects`), Codex (`%USERPROFILE%\.codex\sessions`) and Gemini CLI (`%USERPROFILE%\.gemini\tmp`, only the `chats` folders) and takes the time, the model name and the token counts of each answer. The first time this reads everything, later only what is new. The result is kept in `%APPDATA%\Camel\ai-activity.json`: the day, the AI and two token counts per message for 40 days, then only daily totals for up to 400 days, so days stay visible after a tool deletes its old files. File paths and message ids are stored only as hashes, and no prompt, answer, title or project name is stored. Nothing is sent anywhere. The same **Claude Code sessions** switch turns it off; delete the file to forget the history.

**Crashes.** If Camel crashes, the reason is appended to `%APPDATA%\Camel\crash.log`. Nothing is sent anywhere.

**Updates.** A download is accepted only from this repository's release downloads, only when its SHA-256 matches the one
published with the release, and only when `camel.exe.sig`, an Ed25519 signature made by the release workflow, verifies
against the public key built into Camel (`src/services/update.rs`). Someone who could upload release files but lacks the
signing key cannot ship an update. The executable is not Authenticode-signed, so Windows SmartScreen may still warn on
first run.

### Administrator rights

The release build asks for administrator rights when it starts: it reopens itself through the UAC prompt and the
unelevated copy exits. That is what lets the Apps tab move leftover folders out of `Program Files` and switch off
machine-wide startup entries. If you decline the prompt, Camel keeps running without admin rights, and the actions that
need them say so. Start it with `--no-elevate` to skip the prompt. Debug builds (`cargo run`) never ask.

Running elevated has side effects:

- **Start with Windows** registers a scheduled task instead of a `Run` entry, because Windows silently skips elevated
  programs listed under `Run`. The task runs elevated only when `camel.exe` sits under `Program Files`; from a folder you
  can write to (such as Downloads) it starts without admin rights, so a swapped exe cannot gain them at logon.
- Windows blocks drag and drop from a normal Explorer window into an elevated window, so dragging files onto the shelf
  does not work in the release build.
- Programs, files and links you open from the dock, Spotlight or the shelf still start as you, without administrator
  rights: Camel has Explorer open them. Only the uninstaller of a program installed for all users inherits Camel's rights.

## Build from source

Requires Windows 10 or 11 and Rust 1.95 or newer (`rustup update stable`).

```powershell
git clone https://github.com/Hytam-Tech/Camel.git
cd Camel
cargo run --release
```

The release build is `target\release\camel.exe`, a single file you can copy anywhere.

Before sending a change, run:

```powershell
cargo fmt --check
cargo clippy --all-targets
cargo test
```

`rustfmt.toml` sets the line width to 160. A few tests talk to the real system and are skipped by default: run
`cargo test --bin camel clipboard_round_trip -- --ignored` (writes to the clipboard) or `finds_lyrics_online` (needs the
network) by hand.

### Releases

The version lives in `Cargo.toml`. Pushing a tag that matches it (`v0.2.2` for `version = "0.2.2"`) starts the
[release workflow](.github/workflows/release.yml), which tests, builds on Windows, signs the exe and publishes
`camel.exe` together with `camel.exe.sha256` and `camel.exe.sig`. Camel's updater reads that release.

Signing needs the repository secret `UPDATE_SIGNING_KEY`: an Ed25519 private key in PEM form
(`openssl genpkey -algorithm ed25519 -out key.pem`). Its public half is `SIGNING_KEY` in `src/services/update.rs`, and the
test `the_compiled_in_key_matches_the_release_signing_key` fails if the two drift apart. Without the secret the workflow
refuses to publish. A fork that ships its own releases needs its own key pair, its own `SIGNING_KEY` and its own `REPO`.

### Project layout

```
src/main.rs                  entry point
src/app/                     the notch window
    mod.rs                   app state, input, animation, window sizing
    draw.rs                  closed pill, toast and the tab bar
    spotlight_view.rs        Spotlight panel
    dock_view.rs             the dock that replaces the taskbar, in its own window, built with GPUI Kit
    dock_view/flyouts.rs     its panels: calendar, notifications, sound, network, system, tray icons
    dock_view/start_menu.rs  the Start menu panel
    pages/                   one file per page: media, mixer, clock, timer, tasks, controls, stats, shelf, clipboard, apps, settings
    layout.rs                golden-ratio and Fibonacci layout tokens, with tests
    widgets.rs               small drawing and input helpers
    icons.rs                 icons, sliders, switches, notch shape
    prelude.rs               what every page imports
src/services/                what talks to Windows or the network
    media.rs  lyrics.rs      Windows media session, lrclib lookup and LRC parsing
    mixer.rs  monitor.rs     WASAPI volume and mute, battery, CPU/RAM, disk, network, top processes, mic/camera, clipboard, memory trim
    system.rs  radios.rs     clock format, keyboard, network, audio output; Wi-Fi and Bluetooth
    weather.rs  update.rs    Open-Meteo weather, release check with a verified download
    rates.rs                 exchange rates from the European Central Bank
    holidays.rs              Indonesia's public holidays for the dock calendar
    loopback.rs router.rs    per-app capture and the Mix to router
    paste.rs                 pasting a picked clipboard item into the app that was in front
    platform.rs              tray, hotkeys, fonts, window frame, elevation
    genie.rs                 windows shrinking into and growing out of their dock icon
    taskbar.rs               hiding and restoring the Windows taskbar, the dock's screen strip, window list
    tray.rs  wifi.rs         the programs' tray icons, received in the taskbar's place; Wi-Fi networks and saved profiles
    winkey.rs                the Windows key on its own, for the Start menu
src/features/                logic that needs no window
    actions.rs  spotlight.rs Spotlight actions and search, calculator, unit conversion
    channels.rs              mixer channels: which app belongs where
    apps.rs  clipboard.rs    installed programs and uninstall, clipboard history, search and pins
    secrets.rs               guessing which copied text is a password, key or card number
    focus.rs  reminders.rs   focus timer and rounds, reminders and to-dos
    notes.rs  worldtime.rs   quick notes, time in other cities and days to a date
    currency.rs              money questions: reading amounts, converting, formatting
    settings.rs              settings file and autostart
    dock.rs                  which windows the dock shows, pins, what a click does
    start.rs                 the Start menu's pins, how often apps are used, arrow keys
```

## Design rules

Layout numbers are not picked by eye. They are named constants in `src/app/layout.rs`, and its tests fail if a screen drifts
from them:

- **Margins:** every screen has a 16 px left and right margin, on a 4 px grid. List rows start at the margin and inset
  their text by 8.
- **Vertical rhythm:** content starts 5 px under the tab bar (y = 35). Every screen keeps at least 5 px free above the
  bottom edge, including a six-row calendar and the apps list with its leftovers banner.
- **Spacing scale:** gaps come from the Fibonacci numbers 3, 5, 8, 13, 21, 34, whose neighbours keep the golden ratio, so
  nested paddings compose without looking arbitrary. Small gaps are 5, standard 8, large 13.
- **Golden ratio:** the content width (428 px) is cut 1.618 : 1 with a 13 px gutter. The Clock puts the time and date in
  the wide column (256 px) and the month in the narrow one (159 px). The Timer puts its controls in the wide column
  and the progress ring in the narrow one. A closed tab is a pill the height plus one Fibonacci step wide; the chosen group opens and the chosen page shows its name beside its icon.
- **Icons in buttons:** icons are drawn at 16 px and scaled to fit, leaving one Fibonacci step (5 px) above and below, never
  smaller than half size. A 24 px tab pill gets a 14 px icon.
- **Grouped buttons:** related buttons share one rounded track with segments, like the tab bar. The timer's presets are
  one group and its − and + another, with Reset standing alone. The tab bar is grouped by what the pages are for
  (media, time, shelf, system), and only the chosen group is open.
- **Today in the calendar:** the disc behind today is wider than the digits (17 px for two digits) and still clears the
  rows above and below.
- **Icons:** one drawing language, a 1.5 px stroke with round caps and joins, and rounded corners.

The Settings screen is the densest, so its two groups are the one place where rows are tighter (21 px).

## Known limitations

- Windows only. Camel relies on Windows media controls, WASAPI, the registry and DWM.
- The Apps tab covers classic desktop programs. Microsoft Store apps, Windows updates and hidden system components are not
  listed.
- Spotlight indexes up to 60,000 files, and the index lives in memory only.
- Mic and camera dots read the Windows privacy consent store, so they follow what Windows itself reports.
- Lyrics follow the position the player reports. Some browsers report none at all; Camel then counts the time itself from
  the start of the track, and you click the line you hear to correct it (the seek bar is hidden in that case).
- A music video without YouTube subtitles, or one with a story break in the middle of the song, can still run out of sync.

## Contributing

Bug reports, ideas and pull requests are welcome.

- **Found a bug or want a feature?** Open an [issue](https://github.com/Hytam-Tech/Camel/issues). For a bug, say which Windows
  version and which player or app was involved, and what you expected.
- **Sending code?** Keep the checks above green, add a test for logic that can be tested without a window, and keep layout
  numbers in `src/app/layout.rs` rather than in the drawing code. One change per pull request keeps review quick.
- **Security problem?** Please do not post details in a public issue. Use **Report a vulnerability** on the repository's
  Security tab, or open an issue that only says you found one and ask for a private channel.

By contributing you agree that your work is released under the same [MIT License](LICENSE).

## License and credits

Camel is released under the [MIT License](LICENSE): use it, change it, share it, even sell it, as long as the copyright
notice stays.

- Font: Open Sans, embedded in the exe, under the SIL Open Font License ([assets/OFL.txt](assets/OFL.txt)).
- Lyrics: [lrclib.net](https://lrclib.net).
- Demo video: music by Sascha Ende ([ende.app](https://ende.app/en), [CC BY 4.0](https://ende.app/en/standard-license)), sound effects by [Kenney](https://kenney.nl) (CC0).
- The Rust crates Camel is built from keep their own licenses (MIT, Apache-2.0 and similar).
- Logo, app icon and favicon live in `assets/brand/`. See [assets/brand/BRAND.md](assets/brand/BRAND.md) for colors, sizes
  and usage.

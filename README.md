# Utilify

Utilify is a set of macOS menu-bar utilities. It shows network activity and
storage, keeps the Mac awake, controls the fans and reads temperatures,
downloads files over several connections at once, and has a data workbench
that ports [CyberChef](https://github.com/gchq/CyberChef)'s operations to
native Rust.

## The menu-bar strip

The strip redraws every tick (0.5, 1, 2 or 5 s). It is drawn on the point
grid with its own 5×7 pixel digits, so it is the same sharp picture on a
Retina display and a plain one. From left to right:

- a temperature from any sensor (CPU Core Average by default) over the
  fastest fan's speed, each with a level bar under it. Solid is the value,
  dots are the rest of the range.
- the network speed, download and upload added together (`7.6M`, fixed width
  so the item doesn't jitter). It is green with a ▼ when download is the
  larger of the two and yellow with a ▲ when upload is.
- under it, how much of the startup disk is used (`62%`).

A capsule at the left end shows while a keep-awake session runs. The network
speed, temperature and fan speed can each be turned off in System or from the
menu's "Show ... in Menu Bar" items. The storage percentage always shows.

The strip follows the light or dark menu bar, and dims with the other items
on a display that isn't the active one.

Left click opens the deck. Right click opens the menu: Open Utilify, Open
Workbench, Keep Awake, Fans, Downloads, the refresh interval, the "Show ... in Menu
Bar" toggles, and Quit. Hovering the item shows free space and any
keep-awake session (and both rates, when the strip doesn't show the speed).

## The deck

The deck is the window that drops from the strip. It has no tabs. At rest it
is a grid of five live instruments over a line of system state:

- Network: a dithered graph with download above the baseline and upload
  below it, the current rates and the link.
- Thermal: the temperature, a gauge per fan and the hottest sensor.
- Storage: the volume as a block matrix. Used space is solid, free space is
  dots, and the warning and critical zones are marked.
- Awake: one switch, and the usual lengths.
- Downloads: a strip under the network graph, with the file that's running and
  which parts of it have arrived.

Press an instrument and it grows in place to fill the deck with everything
it can do. The others shrink into a rail on the left that stays live;
press one to hop to it.

- Network zoomed: totals since launch and an on-demand speed test that
  measures latency idle and under load.
- Thermal zoomed: fan control, presets and every temperature sensor.
- Storage zoomed: used space over the last 30 days, and the thresholds.
- Awake zoomed: every way to start a session, and its options.
- Downloads zoomed: a field for links, the list of files, and the presets and
  options.
- System (the button at the bottom right): what the menu bar shows,
  notifications, the health checks, launch at login, Reset and Quit.

It follows the system's light or dark appearance. 1 to 4 zoom an instrument,
D opens Downloads, 5 or ⌘, opens System and 0 goes back to the grid. ⌘D opens
Downloads with the cursor in the link field, and ⌘V anywhere in the deck puts
the copied link there, so ⌘V then Return starts a download. ⌘] and ⌘[ (or ⌃Tab and
⌃⇧Tab) step through them. Esc steps back out, and from the grid closes the
deck. ⌘W closes it, ⌘B opens the workbench and ⌘Q quits.

### Storage colours

The storage bar is green below 50% used, yellow from 50% and red from 80%.
Both lines can be changed in Settings. Crossing into red posts a
notification, once per crossing. It re-arms after usage drops 2 points below
the red line, and starting up already in the red doesn't notify.

### Keep awake

Keep awake has the options from
[Amphetamine](https://apps.apple.com/app/amphetamine/id937984704)'s menu. You'll
find them in the menu's Keep Awake submenu and in the deck's Awake instrument.

You can start a session:

- indefinitely (⌘I)
- for 5 to 45 minutes or 1 to 12 hours, or a custom length or "until 18:30"
  from the deck
- while an app runs (pick one of the running apps; the session ends when it
  quits)
- while a file downloads: any `.download`, `.crdownload` or `.part` file in
  Downloads, or one of Utilify's own downloads (⌘F). It ends a minute after the last one goes.
- while the network is busy. It ends after 2 minutes under 50 KB/s.

End Current Session is ⌘X. The deck shows the time remaining and whether
the session started by hand or at launch.

Session options let the display sleep, let the Mac sleep when the lid
closes, and allow the screen saver after N minutes without input. Blocking
lid-close sleep only works on AC power, because macOS ignores it on battery.
Blocking display sleep also blocks the screen saver, so Utilify starts the
screen saver itself.

Quick settings start a session at launch, notify when a session ends, and
launch Utilify at login (macOS 13 or later, bundled app only).

While a session runs, a pill shows left of the menu-bar icon. The total time
kept awake is stored across launches in `awake.json`. Sessions hold IOKit
power assertions, which macOS drops if Utilify quits or crashes. Check them
with `pmset -g assertions`.

### Fans

Fan control works like [Macs Fan Control](https://crystalidea.com/macs-fan-control),
in the deck's Thermal instrument and in the menu's Fans submenu.

Each fan is listed ("Left side" and "Right side" on two-fan Macs, otherwise
"Fan N") with its current, minimum and maximum speed and how it's driven:

- Auto: the system's own control.
- Constant: a speed you set, in 100 rpm steps.
- Sensor: pick a sensor and two temperatures. The fan stays at its minimum up
  to the first, reaches its maximum at the second, and moves linearly in
  between.

A curve only lowers the fan once the sensor is 2 °C below the reading that
set the speed, and changes speed by at most 1000 rpm/s up and 250 rpm/s down,
so it doesn't hunt. If a curve's sensor disappears, that fan goes back to
automatic.

There are two built-in presets, Automatic (every fan on automatic) and Full
blast (every fan at its maximum). Save the current controls under a name to
make your own. Rename one with the pencil, or delete it (the toast offers
Undo). Editing a
fan inside a preset edits the preset. Otherwise the edit becomes the "Custom"
set. The menu lists the fans with their control, the presets with a check on
the active one, and Show Fans…. Presets are kept in
`<Application Support>/dev.utilify.app/fans.json`.

The instrument also lists every temperature sensor by group (CPU, GPU, SoC, battery,
storage and so on), refreshed every 2 s. It flags the readings as stale if
they stop arriving.

Setting speeds needs the fan helper (see Install). Without it, or for a
non-admin user, it shows a banner saying what to do, with the commands
ready to copy, and the controls stay disabled. Speeds and temperatures still
show. It also warns when another tool, such as Macs Fan Control, holds
the fans, when fans run high on battery, and when the helper reports an
error. Quitting Utilify or choosing Automatic puts every fan back on
automatic. If Utilify crashes, the helper does it when the connection drops.
On Intel Macs the fans are read-only.

### Downloads

Utilify downloads a file the way [aria2c](https://aria2.github.io) does. It
cuts the file into pieces and fetches them over several connections. When a
connection runs out of work, it takes over half of the biggest piece that's
left. The bar for each file is a map of it, so you can watch the gaps close.

Paste an http or https link (or several) in the deck's Downloads instrument.
Files go to your Downloads folder unless you pick another one. Until a file is
whole it has `.utilifydownload` after its name, and it never replaces a file
that's already there.

There are six options:

| Option | Range | What it does |
| --- | --- | --- |
| Connections | 1 to 16 | connections for each file |
| Smallest piece | 1 MB to 1 GB | pieces aren't cut smaller than this |
| Files at once | 1 to 10 | the rest wait their turn |
| Speed limit | none, or 100 KB/s to 100 MB/s | for each file |
| Tries | 1 to 50 | failures in a row before it gives up |
| Timeout | 10 s to 5 min | how long to wait on a silent connection |

And four presets to start from:

| Preset | Connections | Smallest piece | Files | Limit | Tries | Timeout |
| --- | --- | --- | --- | --- | --- | --- |
| Balanced | 6 | 10 MB | 3 | none | 5 | 1 min |
| Fastest | 16 | 1 MB | 5 | none | 5 | 30 s |
| Gentle | 2 | 20 MB | 1 | 2 MB/s | 10 | 1 min |
| Patchy | 4 | 2 MB | 2 | none | 20 | 20 s |

Changing an option overrides it on top of the preset in use. The preset gets a
+ after its name, and each changed option shows what it was. Every preset
remembers its own changes, so you can switch away and back. Reset drops them,
and Save turns them into a preset of your own. Changes also reach files that
are already downloading.

Pausing keeps what has arrived, and so does quitting: unfinished downloads
carry on the next time Utilify starts. If the file changed on the server in
the meantime, it starts over. A server that can't send parts of a file gets one
connection. Cancel has an Undo for 15 seconds before the partial file is
deleted.

It doesn't do torrents, FTP or Metalink, and it can't see your browser's
logins, so a link that needs one fails with the server's answer.

The options are kept in `<Application Support>/dev.utilify.app/downloads.json`
and the list in `download-queue.json` next to it.

### Notifications

Every notification has its own switch in Settings › Notifications, under a
master switch. Clicking one opens the deck on what it's about. Utilify can tell you
when:

- the fans are held at full speed on battery. It waits 10 minutes, then
  reminds you hourly while it lasts, with Set to Automatic and Snooze 1 Hour.
- the battery runs low during a keep-awake session, at 20% (adjustable) and
  again at half that, capped at 10%. It offers End Session.
- the Mac switches to battery while a session blocks lid-close sleep, which
  macOS ignores on battery.
- a timed session will end in 5 minutes, with Add 30 Minutes. Off by
  default.
- macOS is throttling the Mac to cool it down.
- the overheating guard takes the fans back.
- the fan helper stops answering while you have the fans set.
- another app takes the fans.
- the network has been offline for a minute. Off by default.
- a speed test finishes while the deck is closed.
- a download finishes or fails while the deck is closed, with Show in Finder
  or Try Again.
- storage crosses into red.
- a keep-awake session ends.

Each condition has to last a short while before it posts, and posts once per
occurrence (hourly for fans on battery). Its notification is taken back when
the condition clears, and quitting takes back the rest. The rules live in
`utilify-core/src/alerts.rs`. Notifications only work from the bundled app,
because macOS needs a bundle identity to deliver them.

### Health checks

Shortly after launch and every 15 minutes, Utilify checks that:

- its data folder is writable and its saved files parse
- the disk and the network can be read
- `networkQuality` is there
- the fan helper answers and fan readings keep coming

The results are in System › Health, which also has a Check now button. A
failing check shows in the deck's system line and as a banner in System.

When a save fails, a banner says why and Utilify retries every 30 s. When a
saved file doesn't parse, Utilify moves it aside as
`<name>.corrupt-<time>.json` instead of overwriting it, and says so once.

## The workbench

Open it with ⌘B in the menu, the Workbench button in the deck's System
panel, or `utilifyctl workbench open`. It's a full window that holds tools.
A rail on the left lists them, and adding one is one entry in a registry
(`tools/mod.rs`). There are two so far.

Pipeline is CyberChef's core: operations chained into a recipe. It reads top
to bottom as one flow, with the input card first, then a card per step, then
the output. Each step card has its arguments, the size and entropy of what it
produced, how long it took and a one-line preview, so you can see where data
changes shape. Select any stage and the inspector on the right shows it in
full as text or hex, with Copy and Save.

There is no operations pane. ⌘K (or ⌘F) opens a palette that searches
operations by name, category and description, favourites first; Enter adds
the pick after the selected step, and the + between two cards adds it there.
⌘D marks a favourite. Each step can be disabled, given a breakpoint (Step
runs on from it), moved or removed. When a step fails, the error shows on
that step and the ones after it are dimmed.

Auto bake reruns the recipe on a background thread after every change,
starting from the first step that changed. ⌘↩ bakes by hand. Input is typed
text or a file: use Open file (⌘O) or drop one on the window. Output can be
copied, saved, or used as the next input.

Inspect looks at one piece of data, typed or from a file: a histogram of its
byte values, the most common bytes, and the same text and hex views.

Paste takes a recipe as CyberChef JSON, its `Op_Name(args)` chef format, or a
CyberChef URL (with its input). Copy gives chef format. The recipe, the input
(up to 256 KB), auto bake and favourites are kept in
`<Application Support>/dev.utilify.app/workbench.json`.

So far CyberChef's "Data format" category is ported, and the palette lists
the rest as unavailable. The codecs come from maintained libraries and the
utilify-codecs crates (see `workbench/utilify-chef/DEPENDENCIES.md`).

The workbench is a separate program, `utilify-workbench`, inside the app
bundle. Utilify starts it when you open the workbench, and it quits when you
close its window, so it uses no memory the rest of the time. While it's open,
it shows in the Dock. Opening it again brings the open window forward.

It's also optional. It needs utilify-codecs to build, so a copy of Utilify
built without that checkout leaves it out. In that copy the menu item is off,
the deck's Workbench button is dimmed, and `utilifyctl workbench open` exits
with status 1.

## The command line

`utilifyctl` reads and changes what the deck and the menu do, from a
terminal. It talks to the running app, so a change made with it shows up in
the menu bar and the deck straight away, and a change made in the
deck shows up in `utilifyctl` on its next refresh. The workbench's
operations aren't in it yet; `utilifyctl workbench open` opens the window.

```sh
utilifyctl                       # the overview
utilifyctl watch                 # a live view, one tab per part of the deck
utilifyctl network -w            # one tab, live
utilifyctl speedtest             # runs one and waits; Ctrl-C cancels it
utilifyctl speedtest copy        # the last result, on the clipboard
utilifyctl storage               # use, bar colours, 30 days of history
utilifyctl awake start 2h        # or: until 18:30, app Xcode, download, network
utilifyctl awake extend 30m
utilifyctl awake stop
utilifyctl fans use full-blast   # or automatic, custom, or one of your presets
utilifyctl fans set left 3000    # or auto, max, curve cpu_core_average 50 85
utilifyctl fans save Quiet       # also rename and delete
utilifyctl sensors
utilifyctl downloads             # the list, the options and a map of each file
utilifyctl downloads add -x 16 --limit 5M https://example.com/big.iso
utilifyctl downloads use gentle  # or one of your presets
utilifyctl downloads set connections 8   # reset drops the changes, save keeps them
utilifyctl downloads pause       # also resume, cancel, clear, presets and folder
utilifyctl settings              # every setting, with its key
utilifyctl settings set awake_allow_display_sleep off
utilifyctl health run            # health fix <id> runs a check's fix
utilifyctl open fans             # opens the deck on a panel
utilifyctl workbench open
```

`utilifyctl --help` lists the rest: problems, snooze, login, launch and quit.
Each command also has its own `--help`.

The live view (`watch`, or `-w` on a tab) switches tabs with 1 to 7 or the
arrow keys and quits with q. It redraws at the app's refresh interval. Each
frame is written to the screen in one go, and nothing is cleared first, so it
doesn't flicker. Charts are Unicode block characters, and each cell shows
eighths of its height. The live view keeps one connection open and asks for
one snapshot per refresh, so it barely registers in Activity Monitor.

`--json` prints any command's data or outcome as JSON, for scripts (the
live view has no JSON form). The exit status is 0
on success, 1 when something is refused (with the reason on stderr), and 2
when Utilify isn't running. `utilifyctl launch` starts it. The settings
commands also work while Utilify is closed: they edit `settings.json`, which
the app reads when it starts.

Settings take the same values the deck offers. On/off settings take `on`
or `off`. The refresh interval is one of 0.5 s, 1 s, 2 s or 5 s. Yellow
starts below red, and both stay between 5% and 95%. A temperature sensor can
be given by id or by name. Fan speeds are clamped to the fan's range, and
curves run between 20 and 110 °C. Fan changes need the fan helper, as they do
in the deck.

The app listens on `<Application Support>/dev.utilify.app/cli.sock`. Only
your user can open it: the file is mode 0600 and the app checks the uid of
each connection. If that path is too long for a socket, both sides use the
per-user temporary folder instead. `install.sh` links
`Utilify.app/Contents/MacOS/utilifyctl` into the first writable folder of
`/opt/homebrew/bin`, `/usr/local/bin` and `~/.local/bin`. Change the folder
with `UTILIFY_CLI_DIR`, or skip the link with `UTILIFY_NO_CLI=1`.

## Install

```sh
git clone https://github.com/imran-vz/Utilify
git clone https://github.com/imran-vz/utilify-codecs   # for the workbench
cd Utilify
./install.sh
```

The script builds the current source and installs it, so re-run it after
pulling or editing. It needs Rust (https://rustup.rs). The workbench is built
from [utilify-codecs](https://github.com/imran-vz/utilify-codecs), which has to
be checked out next to this repository (`../utilify-codecs`), as the second
line above does. Without that checkout, or if the workbench fails to build,
the script prints a warning and installs everything else.
`UTILIFY_NO_WORKBENCH=1` leaves the workbench out on purpose. The script installs
`cargo-packager` if it's missing, builds `Utilify.app`, puts
it in `/Applications` (or `~/Applications` if that isn't writable; override
with `UTILIFY_INSTALL_DIR`), and launches it (skip that with
`UTILIFY_NO_LAUNCH=1`).

On Apple Silicon it also installs the fan helper, which lets Utilify set
fan speeds. Reading fans and temperatures works for any user, but writing to
the SMC (the chip that runs the fans) needs root, so `utilify-fanhelper` runs
as a root LaunchDaemon: `/Library/PrivilegedHelperTools/dev.utilify.fanhelper`,
loaded by `/Library/LaunchDaemons/dev.utilify.fanhelper.plist`, logging to
`/var/log/utilify-fanhelper.log`. The script asks for your password once
(`sudo`) to put it there. The helper only accepts admin users (its socket,
`/var/run/dev.utilify.fanhelper.sock`, is `root:admin` 0660), only changes
fan modes and target speeds (`Ftst`, `F{n}Md`, `F{n}Tg`), clamps speeds to
each fan's range, and returns the fans to automatic when Utilify disconnects
or goes 15 s without a request, when it's stopped, and after a crash. Skip it
with `UTILIFY_NO_FAN_HELPER=1`; remove it with
`scripts/uninstall-fan-helper.sh`, which stops it (fans back to automatic)
and deletes those files. Intel Macs skip it: fans are read-only there.

## Build and run

```sh
cargo run -p utilify-app            # debug, unbundled
cargo run -p utilify-cli -- status  # utilifyctl against the running app
cargo packager --release -p utilify-app --formats app   # Utilify.app (LSUIElement, no Dock icon)
```

The workbench is in its own workspace, `workbench/`, so the commands above
work without utilify-codecs. The app looks for `utilify-workbench` next to its
own executable, so build it into the same `target/` to use it from
`cargo run -p utilify-app`:

```sh
cargo build --manifest-path workbench/Cargo.toml --target-dir target
cd workbench && cargo test --workspace   # utilify-chef and the window
```

Inside `workbench/`, Cargo uses the main `target/` anyway (set in
`workbench/.cargo/config.toml`), so the two workspaces share compiled
dependencies.

Debug builds read a few environment variables:

- `UTILIFY_DEV_OPEN_WORKBENCH=1` opens the workbench at launch, if it's built.
- `UTILIFY_DEV_OPEN_DECK=1` opens the deck at launch. With it,
  `UTILIFY_DEV_PANEL=network` (or `storage`, `awake`, `fans`, `downloads`,
  `settings`) picks what it opens on, and `UTILIFY_DEV_PIN=1` keeps it open when focus
  moves away.
- `UTILIFY_DEV_SPEED_TEST=1` starts a speed test and `UTILIFY_DEV_AWAKE=1` a
  30-minute keep-awake session.
- `UTILIFY_DEV_QUIT_AFTER=10` quits through the normal path after 10 s. This
  one works in release builds too, for measuring them.

A debug build also draws the deck without running the app, through Rune's
headless flags. The scenes are hand-built states (`--list-scenes` names them):

```sh
target/debug/utilify --snap deck.png --scene home --theme dark --scale 2
```

To try fan control without touching the real fans, run the helper with its
in-memory SMC and point a debug build at it:

```sh
cargo run -p utilify-fanhelper -- --fake --no-root-check --socket /tmp/fans.sock &
UTILIFY_DEV_FAN_SOCKET=/tmp/fans.sock UTILIFY_DEV_OPEN_DECK=1 UTILIFY_DEV_PANEL=fans cargo run -p utilify-app
```

`cargo test -p utilify-core real_helper -- --ignored` (after building
`utilify-fanhelper`) runs the fan controller against that fake helper. `cargo run -p utilify-core --example render_icon -- /tmp/out 8`
samples for 8 s and writes the menu-bar icon as PNGs (`UTILIFY_AWAKE=1` adds
the keep-awake pill, `UTILIFY_FANS=1` the temperature and fan readout).

The logo, an extruded "U" with a green level block, is generated by
`python3 scripts/brand/gen.py`. It writes the app icon source
(`assets/icons/app/utilify.svg`) and the bare mark for dark and light
backgrounds (`assets/brand/`). After changing
it, run `cargo run -p utilify-core --example render_app_icon` to regenerate
`utilify.png` and `utilify.icns`, which the packager bundles, and
`python3 scripts/brand/cards.py` to redraw the site's share image.

## Layout

A Rust workspace. The windows are drawn with
[Rune](https://github.com/anomalyco/rune), a pre-release framework pulled as a
git dependency at a pinned revision (the `[patch.crates-io]` lines in
`Cargo.toml` must name the same one). objc2 covers the AppKit calls Rune has
no API for. The deck uses Geist and Geist Mono.

The model runs on a thread of its own (`engine.rs`) and never touches the UI.
With the deck closed, a tick is a few counter reads and one layer swap in the
menu bar: about 1.5 ms of CPU a second and 16 MB of memory on an M4 Pro,
against 14 ms and 20 MB for the GPUI version this replaced. What made the
difference:

- The strip is a Core Animation layer over a blank status item. Giving the
  item a new image made AppKit redraw the button and its copies on other
  displays, about 9 ms each time.
- The menu is built when it opens, not updated every tick.
- The deck's window, renderer and GPU device exist only while it is open.
- The tooltip no longer changes every second.
- Finder's free-space figure (7 ms) is read only when the file system's own
  free count has moved, and the fans every 4 s while nothing drives them.

```
crates/
├─ utilify-core/   No UI.
│    net.rs       sysctl(NET_RT_IFLIST2): 64-bit byte counters + link speed per
│                 interface; NetMeter turns readings into rates. Only physical
│                 `enN` ports are counted (VPN `utun` traffic also crosses them).
│    disk.rs      startup volume: Finder's "important usage" capacity, statvfs fallback
│    disk_history.rs  used space every 15 min, kept 30 days
│                 (<Application Support>/dev.utilify.app/disk_history.json)
│    awake.rs     keep-awake sessions, IOKit power assertions, idle time, and the
│                 awake total (<Application Support>/dev.utilify.app/awake.json)
│    speedtest.rs runs macOS's `networkQuality -c` (macOS 12+), with a watchdog
│    sensors.rs   named temperature sensors (HID + SMC), Apple Silicon
│    fans.rs      fan controls, curves with hysteresis, presets
│                 (<Application Support>/dev.utilify.app/fans.json)
│    fans/        client.rs (the helper's socket), controller.rs (one tick:
│                 targets, only-changed SETs, PINGs, AUTO ALL), service.rs
│                 (the background thread: every 2 s, or 4 s while idle)
│    downloads.rs download options, presets and the list
│                 (<Application Support>/dev.utilify.app/downloads.json)
│    downloads/   service.rs (the thread: every connection on one libcurl
│                 multi handle), plan.rs (cutting files into pieces, reading
│                 servers' answers), names.rs (links and safe file names)
│    power.rs     AC or battery, charge, Low Power Mode (IOKit power sources)
│    alerts.rs    the notification rules: debounce, repeats, snooze, retract
│    health.rs    the periodic self-checks
│    monitor.rs   one tick: rates, rolling history, session totals, cached disk
│    dither.rs    one-bit drawing with ordered dither
│    strip.rs     the menu-bar strip, drawn into a pixel buffer
│    workbench.rs finds and starts utilify-workbench, or brings it forward
│    ipc.rs       utilifyctl's socket: requests, snapshots, client and server
│    format.rs, history.rs, settings.rs (<Application Support>/dev.utilify.app/settings.json)
├─ utilify-smc/    The SMC: keys, typed values, fans, temperatures (IOKit, no root
│                 needed to read), and the fan helper's wire protocol.
│                 `cargo run -p utilify-smc --example fans` prints fans and all T* keys.
├─ utilify-fanhelper/  binary `utilify-fanhelper`, the root LaunchDaemon that sets
│                 fan speeds. `--socket <path> --no-root-check` (and `--fake` for an
│                 in-memory SMC) run it as a normal user for testing.
├─ utilify-cli/    binary `utilifyctl`. No UI framework.
│    main.rs      the commands, and the live view's loop
│    view.rs      what each command shows, one renderer per tab of the live view
│    chart.rs     sparklines, column charts and bars from block characters
│    term.rs      colour, size, the live view's screen and keys (libc, no
│                 terminal library)
│    parse.rs     durations, times, modes, fans, controls and presets
└─ utilify-app/    binary `utilify`
     lib.rs       startup, and the shell: opening and closing the deck,
                  the status item's events, notification clicks
     engine.rs    the model and its thread: sampling, settings, keep awake,
                  fans, the speed test, downloads; makes snapshots while the deck is open
     status.rs    the status item: the strip as layers, the menu, the tooltip
     control.rs   answers utilifyctl on the engine thread, through the same
                  model methods as the menu and the deck
     deck.rs      the deck: state, zooming, shortcuts
     deck/        one module per instrument (network, thermal, storage, awake,
                  downloads, system), draw.rs (the dithered pictures), kit.rs (the parts
                  they share), theme.rs, logic.rs, scenes.rs (headless states)
     notify.rs    Notification Center
     system.rs    running apps (NSWorkspace) and launch at login (SMAppService)
     placement.rs where the deck goes under the status item

workbench/          A second workspace: needs ../utilify-codecs (see Install)
├─ utilify-chef/   The workbench engine. No UI.
│    dish.rs      the value between operations, with CyberChef's text/bytes rules
│    args.rs      argument kinds (CyberChef's), values and typed access
│    recipe.rs    steps, baking, breakpoints; CyberChef JSON, chef format, URLs
│    ops/         the operations, one module per CyberChef category
│    catalog.rs   CyberChef's full category list, ported or not
│    session.rs   the workbench state kept across launches
│    tests/cyberchef_vectors.rs  CyberChef's own operation tests, run on the port
└─ utilify-workbench/  binary `utilify-workbench`, drawn with Rune
     main.rs      one copy at a time (workbench.lock), then the window
     app.rs       state, shortcuts, persistence
     shell.rs     the tool rail and the title band
     tools/       the registry (mod.rs), pipeline/ and inspect.rs
     engine.rs    baking on a worker thread, incremental and debounced
     palette.rs, fuzzy.rs   the ⌘K palette and its search
     inspector.rs the text and hex views of a stage
     theme.rs, widgets.rs, tex.rs   colours, shared parts, dither textures
     scenes.rs    headless states for snapshots
```

### Porting CyberChef operations

Names, arguments and defaults match CyberChef, so its recipes load unchanged,
but each operation follows its format's specification rather than CyberChef:
where CyberChef deviates from the spec, the port doesn't copy it.
`workbench/utilify-chef/tests/vectors/cyberchef.json` holds CyberChef's operation
tests (exported by `scripts/cyberchef/export.mjs`); every vector whose
operations are all ported must pass, apart from the places CyberChef deviates from
the spec, listed in `known_differences.txt`. `VECTORS=Base64 cargo test -p utilify-chef --test
cyberchef_vectors -- --nocapture`, run in `workbench/`, runs a subset. For behaviour the vectors
don't cover, `scripts/cyberchef/oracle.mjs` bakes recipes with real CyberChef;
see `scripts/cyberchef/README.md`. Ported operations follow CyberChef
(Apache-2.0, Crown Copyright). `workbench/utilify-chef/PORTING.md` has the
port's status and the rule for dependencies: maintained, well-used libraries
for encodings, formats and crypto, with our code as the CyberChef adapter.

### Notes

- Link capacity is the driver-reported `ifi_baudrate`. For Ethernet that's
  the negotiated speed. For Wi-Fi it's the current PHY rate, which moves with
  signal quality. Usage is the busier direction divided by capacity, since
  links are full duplex.
- The "primary" interface is the active `enN` port that has carried the most
  traffic since boot.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md). To report a vulnerability, see
[SECURITY.md](SECURITY.md).

## Licence

Utilify is released under the MIT licence. See [LICENSE](LICENSE).

Some of what's in this repository is other people's work, under their own
licences:

- The workbench's operation names, arguments and defaults, and the test
  vectors in `workbench/utilify-chef/tests/vectors/cyberchef.json`, come from
  [CyberChef](https://github.com/gchq/CyberChef) (Crown Copyright 2016,
  Apache License 2.0).
- `vendor/block` is a patched copy of Steven Sheldon's
  [block](https://github.com/SSheldon/rust-block) crate (MIT).
- The Geist, Geist Mono and Lilex fonts in `assets/fonts` and
  `marketing/fonts` are under the SIL Open Font License. Each has its
  `OFL.txt` beside it.
- `assets/themes/zed-one.json` is MIT. Its licence is
  `assets/themes/LICENSE-one-theme.txt`.

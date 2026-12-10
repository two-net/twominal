# Twominal

A Tauri v2 desktop app with a Rust backend (`src-tauri/`) and a plain HTML/CSS/JavaScript frontend (`src/`). Building and running it needs no Node toolchain.

## Develop

```sh
cargo tauri dev
```

## Build

```sh
rustup target add x86_64-apple-darwin    # once
cargo tauri build --target universal-apple-darwin
```

The app is universal, for Apple silicon and Intel Macs (see [Portability](#portability)).

## Test

```sh
cd src-tauri && cargo test
node --test tests/js/*.test.js
```

The JavaScript tests use Node's built-in test runner with no packages. They live outside `src/` because everything in `src/` ships inside the app.

The performance tests are left out of `cargo test`, as is fuzzing for longer than a few seconds; see [Performance](#performance) and [Reliability](#reliability).

Where each area of SRS ARC-08 is tested:

| Area | Tests |
|---|---|
| Terminal conformance (TERM-03 – TERM-08) | The Core's conformance tests in `term_core/mod.rs`, one per feature of TERM-03, plus attributes, Unicode widths, reflow and scrollback; the queries programs send in `term_core/queries.rs`; the keys and mouse reports programs get in `keys.test.js` and `mouse.test.js`; and that the Core gives the same screen whatever the chunks its bytes come in (ARC-03), in `fuzz.rs`. |
| Smart command line | Highlighting in `command_line/highlight.rs` and `session/shell/words.rs`; completion in `command_line/completion/` and `completion-menu.test.js`; history in `command_line/history.rs` and `history.test.js`; the line itself in `command-line.test.js`; real zsh and bash at the prompt in `session/mod.rs` and `app/tab.rs`. |
| Vim keys | `vim.test.js` for the smart command line, `copy-mode.test.js`, `app/copy_mode.rs` and `app/tab.rs` for copy mode. |
| Each feature off (ARC-04, AT-18) | `input.test.js` routes every key, click and paste with the splash, animation, the smart command line and Vim mode off; `app/tab.rs` runs zsh and bash as plain terminals; the `plain` screenshot shows the app so. |
| The architecture (ARC-01, ARC-02, ARC-05, ARC-07) | `architecture.rs` and `architecture.test.js`; see [Architecture](#architecture). |
| Screenshots of both themes | Outside the test runners, as they launch the app: below. |

The screenshots compare the release build with reference images in `tests/screenshots/`: each theme with colours, attributes, ligatures, box drawing and a highlighted command line with a suggestion, in Vim's Insert mode as by default, each theme with the completion menu, and the plain terminal of AT-18:

```sh
node tests/screenshots/capture.mjs              # builds, then compares every case
node tests/screenshots/capture.mjs --no-build plain
node tests/screenshots/capture.mjs --update     # writes new references; look at each before committing
```

Each case runs in a fresh home with known settings and shell startup files. A failed case leaves its capture and a diff in `tests/screenshots/out/`. The run needs Screen Recording and Accessibility permission for the app it runs from, and Increase Contrast off; `references.json` names the macOS version the references were taken on, as fonts can change between versions.

## Performance

The targets of SRS §5.1 are measured in three ways:

```sh
cd src-tauri && cargo test --release -- --ignored perf_   # the Rust parts, timed
node tests/perf/measure.mjs                               # the app, launched and measured
```

`measure.mjs` builds the app, then launches it in a fresh home for each scenario, so your settings, history and shell startup files play no part: `startup`, `flood`, `idle`, `hidden` and `memory`. Name some scenarios to run only those; `--no-build` measures the last build, `--binary PATH` another one. It needs only Node and macOS's own tools. The `hidden` scenario needs permission to script System Events.

With `TWOMINAL_PERF=<file>` set, the app records what it measures in that file: when each stage of the launch finished, key-to-frame times, suggestion, completion and Find times, dropped frames, and frames that reached a hidden window. Without it, nothing is recorded. To measure real use, start the release build with it set, use the app, then run `node tests/perf/measure.mjs --summarize <file>`.

Results on an Apple M2 Pro running macOS 27.2.1, release build:

| Target | Result |
|---|---|
| PERF-01: first frame ≤ 300 ms | The window is on screen in the theme's colours at 267 ms (median of 10 launches; slowest 284 ms). The page paints the splash or the grid in it at 327 ms. |
| PERF-02: prompt accepts input ≤ 1 s | 497 ms (median of 10; slowest 501 ms), with empty shell startup files. |
| PERF-03: key to frame ≤ 20 ms p95 | Typed into zsh, a key's echo is drawn in 19 ms (p95 of 408 keys; median 13 ms), on a 60 Hz display. At the smart command line the key is drawn in 19 ms, and its highlighting in 19 ms to 20 ms (p95 of about 400 keys, over two runs). Highlighting a typed line takes 0.05 ms (p95) of that. |
| PERF-04: suggestions ≤ 50 ms, completion menu ≤ 100 ms | Suggestions take 3.7 ms (p95) with 1,000,000 commands in the history. Completing in a directory of 10,000 files takes 31 ms (p95) when the directory is read afresh, and 2.5 ms when it was read moments before, as while typing. With real input, a suggestion was drawn 18 ms (p95) after the key, and the menu for a directory of 10,300 files 11 ms after Tab. |
| PERF-05: 1,000,000 lines in ≤ 5 s, input within 100 ms | 1.64 s (AT-16). Meanwhile the page was busy for 18 ms at most, and a keystroke waited 0 ms in the session and on the main thread. ⌃C stops the flood in 1.4 ms (p95). |
| PERF-06: ≤ 1 % dropped frames | With real input: 3 of 1,046 frames late while animating (0.29 %), 3 of 2,360 while output streamed (0.13 %), and none of 115 while scrolling. |
| PERF-07: ≤ 200 MB, plus ≤ 30 MB a tab | 110 MB with one tab and a full scrollback; 2.4 MB for each tab more. |
| PERF-08: idle ≤ 1 % CPU; hidden windows draw nothing | 0.03 % CPU over 30 s with a blinking cursor, across the app and its WebKit processes. No frames are drawn while the window is hidden, though output streams. |
| PERF-09: Find in 100,000 lines ≤ 300 ms | The first match, half way up, is found in 33 ms at 80 columns and 81 ms at 200 columns, after the find bar's 100 ms pause for typing. Counting every match takes 63 ms and 155 ms, a few milliseconds at a time, so output and typing never wait for it. With real input, the match was drawn 170 ms after the last key, the pause included. |

## Reliability

No program output can crash or hang Twominal, and the Terminal Core is fuzz-tested (SRS §5.2, REL-01):

```sh
cd src-tauri && cargo test -- --ignored fuzz_    # random output for 60 s
cd src-tauri && cargo +nightly fuzz run -s none output -- -dict=fuzz/output.dict
```

Both drive `src-tauri/src/fuzz.rs`. Output goes through the session's own filters into the terminal, and between reads the fuzzer acts on the result as the user might: resizing, drawing, selecting and copying, looking for links, copy mode, Find and scrolling. `cargo test` runs 2,000 fixed cases of it. The first command fuzzes for `TWOMINAL_FUZZ_SECONDS` (60 by default); a failure names its seed, and `TWOMINAL_FUZZ_SEED=<seed>` runs that case alone. The second uses libFuzzer through the crate in `src-tauri/fuzz/`, and needs nightly Rust and `cargo install cargo-fuzz`. It runs with `-s none` because AddressSanitizer can't link Tauri on macOS; the code it fuzzes is safe Rust, so it looks for panics, overflows (checked in its builds) and hangs.

alacritty_terminal 0.26 can leave the grid in states its own code then steps out of; `src-tauri/src/term_core/repair.rs` lists them, and Twominal repairs each before reading the grid. Its parser, vte 0.15.0, can drop text after a character that one read of the pseudo-terminal cut in two, so output reaches it in whole characters, and the Terminal Core gives the same screen however its output is cut (ARC-03). Output that would flood the app is kept within bounds:

- An OSC sequence that never ends is dropped past a limit: 16 MiB for the clipboard, 4 KiB for a title, 64 KiB otherwise.
- A cell keeps at most 16 combining marks.
- A bell reaches the window at most every 100 ms, and a title every 50 ms.
- Replies to a program that never reads them stop at 1 MiB unread. What you type always goes.

Each tab's session runs on threads of its own. A bug in one ends that session alone: its tab says so, with Restart and Show Report, and the other tabs carry on (REL-02).

The history is written whole or not at all: to a new file, flushed to disk, then renamed over the old one. Several Twominal processes can share it. Each saves under a lock, `history.jsonl.lock`, first taking in what another saved since, so no process's commands are lost (REL-03). A history file that can't be read is never written over.

If the smart command line fails, the shell's own line editor takes over for the rest of that prompt. It gets the line as it stood, and the key you pressed. The next prompt starts afresh (REL-04).

Crash reports are kept on this Mac only, and never sent anywhere (REL-05). They go in `~/Library/Logs/Twominal/`, which keeps the newest 20. Each holds what failed and where, with the app's and macOS's versions. It may hold text from the moment of the failure, such as a file name in an error message, but never the line you were typing. Reports are yours to read, delete or send. In a tab that failed, Show Report reveals the newest in the Finder, and Console.app lists them under Log Reports. Crashes in native code are reported by macOS itself, in `~/Library/Logs/DiagnosticReports/`.

## Privacy and security

Nothing you type, see or keep in Twominal leaves your Mac (SRS §5.4, SEC-01). It has no network code of its own: no updater, no analytics, and no crash reports sent anywhere. Its pages may talk to the app alone, as their content security policy says, and can neither leave the app's own pages nor open windows. Programs you run in it, such as `ssh`, use the network as they always do. `tests/js/privacy.test.js` keeps it so.

The settings file, the history, the app state and the shell integration scripts, and their folders, can be read and written by you alone (SEC-02; see [Files](#files)). Twominal writes them so, and puts them right whenever it reads them: one an editor saved anew, or one opened up with `chmod`, is made private again, the settings file at once and the others at the next launch.

While a program reads what you type without showing it, as `sudo`, `ssh` and `read -s` do for a password, the smart command line stays out of the way (SEC-03). Every key goes to the program, and nothing is suggested, coloured or kept (AT-10). Twominal knows it from the terminal's own settings, echo off while a whole line is read, so this holds even for a password asked for at the prompt, as by a shell hook or a program in the background.

A paste never runs on its own (SEC-04). At the prompt, the smart command line takes it, every line, for you to look over before ↩. Elsewhere it goes to the program as a bracketed paste, which the program takes as text. A program that never asked for bracketed paste, such as macOS's own bash, would run each line as it arrived, so Twominal first asks about a paste with a line break in it: "Paste 3 lines?". Such a paste is text alone: control characters other than tab are left out, so it can't press a key that runs or edits the line. Text put in by a service, or dropped, goes the same way.

Programs may write the clipboard, as Vim's `"+y` does, unless `advanced.allow-clipboard-writes` is off, and can never read it (SEC-05). Nothing a program sets comes back to it as if typed: Twominal never reports a window title, and its answers to a program's questions are codes, never the program's own text.

With ⌘ held, the link under the pointer is underlined and its real target shown (SEC-06): for a link a program made (OSC 8), the address it leads to rather than its text. A character you couldn't see, such as one that reverses the text after it, is named in its place, as `U+202E`, and a long address loses only its middle, never its host. The bubble says when the link is shown in the Finder rather than opened, as an app or a program is, or why it doesn't open: only web, mail, FTP and file links open, never `javascript:` or `data:` ones. ⌘-click opens what was shown and nothing else; a link that changed since is shown instead. A plain click never opens anything. From the keyboard, `gx` in copy mode shows the target, which VoiceOver reads, and a second `gx` or ↩ opens it.

Twominal ▸ Secure Keyboard Entry (`keyboard.secure-entry`, off by default) keeps other apps from watching the keys you type into Twominal (SEC-07). As in Terminal, it holds only while Twominal is in front, because apps that use your typing, such as text expanders and keyboard utilities, pause everywhere while it holds.

## Accessibility

Twominal needs no setting up: on first launch it follows the Mac's light or dark appearance and Reduce Motion, draws ligatures in its bundled font, and the smart command line is on, with Vim's keys starting in Insert mode (SRS §5.3, USA-03).

### Keyboard

Everything can be done from the keyboard (USA-01). Tab belongs to the terminal and the smart command line, so the window's controls are menu items with keys instead. Any menu item is also reached with the Help menu's search (⇧⌘/), or with ⌃F2 (fn⌃F2 on most Mac keyboards), which moves to the menu bar. Where the mouse would be used:

| With the mouse | From the keyboard |
|---|---|
| Clicking a tab | ⌘1 – ⌘8, ⌘9 for the last tab, ⇧⌘[ and ⇧⌘], or ⌃⇥ and ⌃⇧⇥ |
| Dragging a tab | Window ▸ Move Tab Left, Move Tab Right, Move Tab to New Window and Merge All Windows |
| The tab bar's + | ⌘T |
| Scrolling | View ▸ Scroll: ⌘Home and ⌘End, ⌘PageUp and ⌘PageDown, ⌥⌘PageUp and ⌥⌘PageDown for a line |
| The New output button | ⌘End |
| Selecting and copying text | Copy mode (⇧⌘C): Vim's motions, `v`, `V` or ⌃V to select, `y` to copy |
| ⌘-clicking a link | `gx` in copy mode, twice |
| The completion menu | ⇥, ⇧⇥, the arrow keys and ↩ |
| The settings notice | ⌘, opens Settings where the first problem is; View ▸ Hide Settings Notice puts it away |
| A failed tab's buttons | ⇥ and ⇧⇥ go between them: Retry, Choose Another Shell… and Open Settings when the shell didn't start; Restart and Show Report when it crashed |

In the Settings window, ⇥ and ⇧⇥ move through the controls. While the Mac's Keyboard navigation setting (System Settings ▸ Keyboard) is off, macOS leaves some of them, such as buttons, to ⌥⇥. The arrow keys move through its sections, and ⌘1 – ⌘8 go straight to one.

Menus, shortcuts, full screen and tabs follow the Mac's own apps (USA-02). Windows have Twominal's tab bar rather than the system's window tabs, which are turned off, with the Window menu commands Terminal and Safari have. A tab dragged out of its bar moves to another window's bar, or to a new window where it is dropped, though a window's only tab moves only to another window; Esc cancels the drag. A moved tab keeps its session running, its scrollback and its command line. The tab bar shows or hides with ⇧⌘T while a window has one tab, and the Settings window doesn't go full screen.

### VoiceOver

The terminal's screen is a region named "Terminal screen", which VoiceOver reads a line at a time (USA-05). A suggestion is read after the line as "suggestion: …". The scrollback is read in copy mode (⇧⌘C): each move reads the line the cursor lands on, or the character or word for moves within the line, and searches read the line they find. The completion menu and history search read the selected entry as it changes, with its place in the list, and a change of Vim mode is said. While VoiceOver runs, the field that takes your typing is an ordinary empty text field, as VoiceOver expects; otherwise it holds a hidden placeholder that saves the energy a blinking caret would cost.

New output is read as it comes, unless General ▸ "Announce new output with VoiceOver" is off (`general.announce-output`). It is read after a short pause, or every second while output keeps coming, up to 10 lines at a time; past three such announcements in a row, "Output continuing." is said once, then the last lines when it stops. What you type isn't read back as output, and a line rewritten in place, such as a progress bar, is read when it stops changing. Nothing is announced from full-screen programs such as Vim or `top`, from tabs in the background, from windows that aren't in front, or while the view is scrolled back, where "New output." is said once instead.

### Motion and text size

Reduce Motion is always honoured (USA-04). With View ▸ Animations ▸ System, the default, turning it on in System Settings ▸ Accessibility ▸ Motion makes animations fades, at once and without a relaunch; Reduced does the same whatever the Mac's setting, and Off has no animation at all. Windows, sheets and full screen are animated by macOS, which follows Reduce Motion itself.

Text can be from 8 to 72 points (USA-06), in Settings ▸ Text or with ⌘+, ⌘- and ⌘0.

## Architecture

Twominal is built from the six components and the thin platform layer of [SRS §6](SRS.md#6-architecture-overview), whose diagram shows how data flows between them (ARC-01, ARC-09). Each component has a folder of the Rust backend, or a set of modules of the page, or both:

| Component | Backend (`src-tauri/src/`) | Page (`src/js/`) |
|---|---|---|
| App and UI | `app/` | `main`, `input`, `shortcuts`, `actions`, `tabs`, `tab-move`, `dialogs`, `find-bar`, `splash`, `overlays`, `indicators`, `notice`, `mouse`, `copy-mode`, `link-label`, `screen-reader`, `settings-window`, `settings-editors`, `settings-form` |
| Smart Command Line | `command_line/` | `command-line`, `completion-menu`, `history`, `info-panel`, `abbreviations`, `vim` |
| Session | `session/` | `keys` |
| Terminal Core | `term_core/` | `cells`, `cell-width` |
| Renderer | | `terminal-view`, `line-layout`, `glyphs`, `scroll`, `motion`, `fonts` |
| Settings and Theme | `settings/` | `appearance`, `settings-store` |
| Platform layer | `platform/` | `ipc` |
| None: the entry point, measuring and testing | `lib.rs`, `main.rs`, `perf.rs`, `fuzz.rs`, `architecture.rs` | `guard`, `perf` |

Each component's interface is listed at the top of its `mod.rs` and of its main modules. In short:

- **App and UI** starts the app (`app::run`) and wires the others together. Every command the page invokes is in `app/ipc/`. In the page, `input.js` decides where each event goes and `main.js` carries it out.
- **Smart Command Line**: plain functions of the line over what the tab's shell reported (`ShellContext`): `suggestion`, `completion`, `highlight_line`, `entered`, `search_history` and the shortcuts. Its state of a tab is a `LineTab`. In the page, `CommandLine` edits the line and `vim.js` gives it Vim's keys.
- **Session**: `Sessions` starts a shell on a pseudo-terminal from `SpawnOptions` and sends what happens as `SessionEvent`s, frames among them. Its methods pass input, pastes, resizes, scrolls and focus; select, Find and look up links on the screen; and take the smart command line's line to the shell. Shells differ only in their Shell Adapter in `session/shell/`: a `ShellAdapter` with its `Dialect`, the shell's syntax as data, and a `LineEditor`.
- **Terminal Core**: `screen` gives what the grid shows as plain data (`Screen`). The rest are pure queries over the grid. It names no other component, needs no window, and gives the same screen for the same bytes.
- **Renderer**: `TerminalView` draws frames and the command line with `drawRun`; `motion.js` is the one clock every animation runs on.
- **Settings and Theme**: the `SettingsStore`. `subscribe` first hands a new listener the settings as they are, then every change, from wherever it came. In each window, `settings-store.js` keeps the copy that parts of the page `watch`.
- **Platform layer**: `platform::*`, and `ipc.js` for the page.

**The session's hook.** Copy mode belongs to App and UI, and the external editor and the directories visited to the Smart Command Line. All three work on a tab's screen and shell, in step with its output, so they run on the session's thread. Each session holds one `Hook`, App's `Tab`, given at spawn. The worker calls it when the view moves, scrolls or resizes, when a frame is built (`decorate`, which adds overlays such as copy mode's status), and when the shell reaches a prompt or finishes a program. The page's commands reach it as closures (`Sessions::call` and `ask_hook`). So the Session names neither App nor the Smart Command Line, while the order of output, keys and copy mode's moves stays the worker's.

**How the rules are kept.** Tests check the rules of §6, reading the table above and §6's "Depends on" column from the documents themselves:

| Rule | Guarded by |
|---|---|
| Every input event has one destination | `input.js` decides for every key, text, paste, click and wheel event (`input.test.js`, AT-18 included); only listed modules listen for keys. |
| Every piece of state has one owner | Only `settings/` and `app/` name the `SettingsStore`; only `settings-store.js` and the Settings window hear its changes. |
| No cycles; the Terminal Core at the bottom | `architecture.rs` checks every `crate::` path of the backend, and `architecture.test.js` every import of the page, against §6. Each file must be in the table. |
| Animation is presentation only | `motion.test.js`: every duration is a token of the one clock, only `motion.js` starts animations, and no timer waits on one. |
| Shell differences live in Shell Adapters | No string outside an adapter names a shell, and a new shell needs only its adapter (`session/shell/`). |
| Per-tab work runs through the hook | As for cycles: the Session may not name App and UI or the Smart Command Line. |

Beside §6's rules, only App and UI names `tauri`, and every crate has a row in [Dependencies](#dependencies) (ARC-07). Only the platform layer reaches the operating system or has code for one OS alone (POR-02): `cfg(target_os)`, foreign functions, native windows, file descriptors (`std::os`), and alacritty's pseudo-terminal beyond its event loop's interface. Tauri tells of a click on the Dock icon with no window open on macOS alone, so App and UI's `RunEvent::Reopen` is the one `cfg(target_os)` outside it, listed in `architecture.rs`. In the page, only `ipc.js` names Tauri's globals (`architecture.test.js`). A known break of a rule would have to be listed in `architecture.rs`, and none is.

## Portability

Twominal runs on macOS 27 and macOS 26, the current release and the one before (SRS §5.6, POR-01), on Apple silicon and on the Intel Macs that macOS 26 still supports. `bundle.macOS.minimumSystemVersion` in `tauri.conf.json` names macOS 26: the release build targets it, and macOS won't open the app on an older release. `portability.test.js` fails should the minimum leave out the release before the Mac's own.

Nothing Twominal asks of macOS is newer than macOS 10.14, and the page's newest web feature, View Transitions (Safari 18), is used only where WebKit has it. Anything newer than the minimum must be checked for before it is used, or the minimum raised.

On macOS 27.2.1, the Intel half of the universal app passes the whole Rust test suite and matches every reference screenshot pixel for pixel, under Rosetta. Twominal hasn't yet run on macOS 26 itself: support for it rests on the minimum above and on Twominal asking nothing newer of macOS.

Only the platform layer knows that Twominal runs on macOS (POR-02). The other components reach the system through it, as plain Rust types: the shell's pseudo-terminal (`Spawned`, with a `Tty` for the terminal's state and a `Wake` that wakes its reader), the clipboard, fonts, appearance, accessibility, files, processes and their locations. Windows are handed to it as the `WindowHandle` every desktop toolkit gives. Where the layer has macOS code, it has a stand-in for other systems that does nothing, so a new platform starts from code that builds and fills in `platform/`. The page reaches the backend and its window through `ipc.js` alone, and its fonts, keys and clipboard through web APIs every webview has. A port would still choose its own keys for ⌘, which App and UI's keymap and the page read as `metaKey`, and its own menu bar for macOS's application menu. Which platform comes next is still open (SRS Q-05).

The backend is type-checked for Linux in Docker, against WebKitGTK:

```sh
docker build -t twominal-linux tests/linux
docker run --rm -v "$PWD":/src:ro -v twominal-linux:/cache twominal-linux
```

## Dependencies

Each dependency is kept on purpose (SRS ARC-07):

| Crate | Why |
|---|---|
| `tauri`, `tauri-build` | Windows, menus, webview and IPC. |
| `serde`, `serde_json` | Data sent to the frontend and the app state file. |
| `alacritty_terminal` | Terminal Core: escape-sequence parser, grid, scrollback, reflow and damage tracking, plus the pseudo-terminal and its I/O loop. |
| `polling` | Names the poller in the pseudo-terminal traits, so the query filter (THM-07, VIM-20, VIM-22) can sit between the pseudo-terminal and the parser, and wake the event loop once a query it held output up for is answered. Already a dependency of `alacritty_terminal`. |
| `libc` | macOS process queries for window titles (foreground process, its name and directory), the account's login shell, and watching the settings file for edits (kqueue). Already a dependency of Tauri. |
| `toml_edit` | Reads the settings file and writes changes back into it, keeping the user's comments, order and layout. Already a dependency of Tauri, whose own `toml` is built on it. |
| `objc2`, `block2`, `objc2-foundation`, `objc2-app-kit` | The platform layer's macOS services: light/dark appearance, Reduce Motion and Increase Contrast with their change notifications, each window's title bar in a chosen theme, the clipboard, the user's locale, opening links and files, the alert sound, asking before quitting while programs run, the panels for exporting and importing settings, keeping the system's window tabs off and the Settings window out of full screen, and finding the window a dragged tab is dropped on. Already dependencies of Tauri. |
| `raw-window-handle` | How App and UI hands a window to the platform layer: the handle every desktop toolkit gives, which Tauri gives for each window on every OS (POR-02). Already a dependency of Tauri. |
| `objc2-core-foundation`, `objc2-core-text` | Listing installed monospaced fonts and which real bold and italic faces each has. Already dependencies of Tauri. |
| `muda` (tests only) | Checks that every default shortcut parses. Already a dependency of Tauri. |
| `unicode-width` (tests only) | Checks that the smart command line's cell widths (`src/js/cell-width.js`) match the Terminal Core's, for every character. Already a dependency of `alacritty_terminal`. |
| `libfuzzer-sys` (fuzzing only) | Runs the Terminal Core under libFuzzer (REL-01). A dependency only of the fuzz crate in `src-tauri/fuzz/`, which is a workspace of its own, so the app never builds it. |

Gzipped manual pages are read with the system's `gzip` rather than a decompression crate. The keyboard layout, which Option-as-Meta needs, is read from the Carbon framework directly rather than through a crate, and Secure Keyboard Entry is turned on and off there too.

## Bundled font

The default terminal font is [Cascadia Code](https://github.com/microsoft/cascadia-code) v2407.24 (FNT-02), in `src/fonts/`: the variable upright and italic faces from the release's `woff2/` folder, about 380 KB together. It is licensed under the SIL Open Font License 1.1 with the Reserved Font Name "Cascadia Code" (`src/fonts/CascadiaCode-LICENSE.txt`), so the files must ship exactly as released: subsetting or otherwise changing them would mean renaming the font.

## App icon

The app icon is the splash's logo, a prompt and a block cursor on a dark tile, in the Dark theme's colours. `src-tauri/icons/app-icon.svg` is its source: the logo of `src/index.html` scaled onto Apple's macOS icon grid, its body filling the 824 px squircle of a 1024 px canvas with no shadow of its own, so macOS 26 shows it as it is rather than inside a grey tile. Every file in `src-tauri/icons/` is made from it:

```sh
cd src-tauri && cargo tauri icon icons/app-icon.svg
rm -r icons/android icons/ios icons/64x64.png    # made too, but not used
```

It is a plain `.icns`, without macOS 26's dark, tinted and clear variants: those need an Icon Composer `.icon` compiled by `actool`, which comes with Xcode, not with the command-line tools the build needs.

## Files

| What | Where |
|---|---|
| Settings file (`settings.toml`) | `$XDG_CONFIG_HOME/twominal/`, else `~/.config/twominal/` |
| History (`history.jsonl`, and `history.jsonl.lock`, which saves take turns on) and app state | `~/Library/Application Support/com.two.twominal/` |
| Shell integration scripts | `~/Library/Application Support/com.two.twominal/shell-integration/` |
| Crash reports (`crash-…txt`, and `page-…txt` for failures the page caught) | `~/Library/Logs/Twominal/` |

All are readable by their owner only, and kept so (see [Privacy and security](#privacy-and-security)). Commands from a private tab (⇧⌘N) are kept in none of them, and private tabs don't reopen after a relaunch.

On first launch, Twominal offers to import `~/.zsh_history` (or the one in `$ZDOTDIR`) and `~/.bash_history` into its history. It only reads them.

## Settings

Twominal ▸ Settings… (⌘,) has every setting, in eight sections. Each change applies to every window at once and is saved to `settings.toml` (see Files), which can also be edited by hand: a change applies as soon as the file is saved. The file holds only the settings that differ from their defaults, so taking a line out restores its default, and so does Restore Defaults, for a whole section. A value that isn't valid keeps its default, and a notice names it until it is fixed. Settings ▸ Advanced exports a copy of the file, and imports one.

```toml
[appearance]
theme = "dark"

[text]
font-family = "JetBrains Mono"
font-size = 14

[command-line.abbreviations]
gco = "git checkout"
L = { expansion = "| less", anywhere = true }

[keyboard.shortcuts]
new-tab = "Cmd+Alt+T"
find = ""
```

| Key | Default | Takes |
|---|---|---|
| `general.show-splash` | `true` | Show the splash screen at launch. |
| `general.always-show-tab-bar` | `false` | Show the tab bar with a single tab. |
| `general.scrollback-lines` | `10000` | Lines of output each tab keeps to scroll back through, 0 to 100,000. |
| `general.visual-bell` | `true` | Flash the window on a bell. |
| `general.bell-sound` | `false` | Play the alert sound on a bell. |
| `general.announce-output` | `true` | VoiceOver reads new output as it comes, except from full-screen programs. |
| `appearance.theme` | `"system"` | `"system"`, which follows macOS, `"dark"` or `"light"`. |
| `appearance.animations` | `"system"` | `"system"`, which is full unless Reduce Motion is on, `"full"`, `"reduced"` or `"off"`. |
| `appearance.smooth-cursor` | `false` | The cursor glides to where it goes, with full animations. |
| `appearance.colors.dark` | `{}` | A table of colours that replace the Dark theme's, by token, such as `term-bg = "#000000"`. Each is `#rrggbb` or `#rrggbbaa`; the tokens are listed in `src/styles.css`. |
| `appearance.colors.light` | `{}` | The same for the Light theme. |
| `text.font-family` | `"Cascadia Code"` | An installed monospaced font. One that isn't installed falls back to the bundled font. |
| `text.font-size` | `13` | Points, 8 to 72. |
| `text.line-height` | `1.2` | Times the font size, 1 to 2 in steps of 0.05. |
| `text.ligatures` | `true` | Join ligatures, in fonts whose ligatures keep to the grid. |
| `text.split-ligatures-at-cursor` | `true` | Draw a ligature's characters apart under the cursor. |
| `text.font-features` | `{}` | A table of OpenType features by tag, each on or off, such as `ss01 = true` or `calt = false`. |
| `command-line.enabled` | `true` | The smart command line: suggestions, highlighting, completions and history at the prompt. Tabs opened while it is off start without it. |
| `command-line.completion-menu-rows` | `10` | The most rows the completion menu shows at once, 3 to 40. |
| `command-line.history-size` | `50000` | Commands kept for suggestions and history search, 100 to 1,000,000. |
| `command-line.abbreviations` | `{}` | A table of abbreviations by name: the expansion, such as `gco = "git checkout"`, or `{ expansion = "…", description = "…", anywhere = true }`. A name is one word of letters, digits and `_.+,:@%-`, not starting with `-`. |
| `vim.enabled` | `true` | Vim keys on the command line; `false` for the standard ones. |
| `vim.start-mode` | `"insert"` | The mode each prompt starts in: `"insert"` or `"normal"`. |
| `vim.clipboard` | `"system"` | Where yank, delete and put keep text: `"system"`, the clipboard, or `"registers"`, Twominal's own. |
| `vim.escape-keys` | `""` | Two keys that leave Insert mode when typed one after the other, such as `"jk"`, or `""` for none. |
| `keyboard.left-option-key` | `"meta"` | `"meta"` sends ⌥ combinations to programs as Meta; `"character"` types the special characters ⌥ makes. |
| `keyboard.right-option-key` | `"character"` | The same for the right Option key. |
| `keyboard.secure-entry` | `false` | Secure Keyboard Entry: while Twominal is in front, other apps can't watch what you type in it. |
| `keyboard.shortcuts` | `{}` | A table of menu shortcuts by action, such as `new-tab = "Cmd+Alt+T"`; `""` takes an action's shortcut away. The actions are listed below. |
| `shell.path` | `""` | The shell new tabs run, as an absolute path, such as `"/bin/zsh"`; `""` for the account's login shell. |
| `shell.when-exits` | `"close"` | `"close"` closes the tab, `"keep"` keeps it, showing how the shell ended. |
| `advanced.allow-clipboard-writes` | `true` | Programs may write the clipboard, such as Vim's `"+y`, even over SSH. They can never read it. |

A shortcut is written as modifiers and a key joined by `+`, such as `Cmd+Shift+BracketLeft` or `Ctrl+Alt+F5`, with `Cmd`, `Ctrl`, `Alt` (or `Option`) and `Shift`. It needs ⌘, ⌃ or ⌥ unless it is a function key, and can't be a key another action, macOS's own menu items or the smart command line already use. The actions are:

- Windows and tabs: `new-window`, `new-tab`, `new-private-tab`, `close-tab`, `close-window`, `show-prev-tab`, `show-next-tab`, `move-tab-to-new-window`, `merge-all-windows`, `prev-tab`, `next-tab`, `select-tab-1`, `select-tab-2`, `select-tab-3`, `select-tab-4`, `select-tab-5`, `select-tab-6`, `select-tab-7`, `select-tab-8`, `select-tab-9`, `move-tab-left`, `move-tab-right`, `always-show-tab-bar`, `settings`, `hide-settings-notice`, `keyboard-shortcuts`, `welcome-tour`
- Application: `secure-keyboard-entry`, `theme-system`, `theme-dark`, `theme-light`, `animations-system`, `animations-full`, `animations-reduced`, `animations-off`, `smooth-cursor`
- Terminal: `copy`, `select-all`, `copy-mode`, `find`, `find-next`, `find-previous`, `zoom-in`, `zoom-out`, `zoom-reset`, `font-settings`, `scroll-to-top`, `scroll-to-bottom`, `page-up`, `page-down`, `line-up`, `line-down`
- Smart command line: `undo`, `redo`, `smart-command-line`, `smart-command-line-tab`, `vim-mode`, `clear-history`, `abbreviations`

## Shell integration

The smart command line needs to know when zsh or bash waits at its prompt. Twominal starts them with a small integration script, written to the location above each launch, without touching the user's own startup files:

- **zsh** stays a login shell. `ZDOTDIR` points at Twominal's `.zshenv`, which restores the user's `ZDOTDIR` and `.zshenv` before anything else loads.
- **bash** runs the script as its `--init-file`, which reads `/etc/profile` and the first of `~/.bash_profile`, `~/.bash_login` and `~/.profile` itself, since a login shell would ignore it. bash therefore reports that it is not a login shell.

The scripts mark prompts and commands with OSC 133 sequences that carry a per-session token. zsh binds three private keys: one runs a command, one hands the line to zsh's own editor, and one runs a program at the prompt, such as the editor for ⌥E or `man` for ⌥H. bash gets its commands typed into readline instead, and binds only the third key. Since a `bind -x` function can't read the bytes that follow its key, the command waits in a private file (mode 0600, in the 0700 per-process temp folder) whose path the script reads from `TWOMINAL_PROGRAM` and unsets. bash 3.2 runs such a function only for a key of two bytes, so there the private key types ⌃X ⌃^, which runs it. Once the program ends, the scripts mark `R`: the prompt is the same, and the smart command line takes back the line it had. They also report the shell's `PATH` whenever it changes, so suggestions offer the commands the shell would find; the app's own `PATH` is no guide when it starts from Finder. Likewise they report the shell's aliases, functions and builtins, and whether `autocd` and interactive comments are on, so highlighting can tell a command the shell would run from an unknown one, and Tab can complete them. The names of the shell's variables come last, for completing `$NAME`, and the editor `$VISUAL` or else `$EDITOR` names comes in an `E` mark whenever it changes, for ⌥E. Completion's own functions, whose names start with `_`, are left out, and the list is cut at 64 KB. Other shells, fish included, start unchanged, as does every shell while the smart command line is turned off.

In a private tab the shell also gets `TWOMINAL_PRIVATE`, which the script reads and unsets. Once the user's startup files have run, zsh unsets `HISTFILE` and bash sets it to `/dev/null`, so neither saves the tab's commands. An unset `HISTFILE` would send bash's `history -a` to `~/.history`.

## Vim and Neovim

Programs learn what the terminal can do by asking it, and Twominal answers what alacritty_terminal doesn't (VIM-20 – VIM-24):

- Neovim uses curly and coloured underlines only once the terminal reports back the rendition it just set (DECRQSS), and over SSH, where `COLORTERM` doesn't reach, it asks for terminfo capabilities (XTGETTCAP) before it uses true colour. Twominal answers both.
- A program can turn on the kitty keyboard protocol's disambiguate flag, as Neovim does by itself. Esc and every ⌃ or ⌥ combination then arrive as `CSI u` sequences, so ⌃I is not Tab, and Esc needs no timeout. Each screen keeps its own flags, so a program that ends without turning them off leaves the shell's keys alone. The protocol's other flags are not supported, and a program asking for them is told so.
- OSC 52 writes the clipboard, from `"+` and `"*` alike, unless clipboard writes are turned off; XTGETTCAP tells programs which. Programs never read the clipboard (SEC-05), so a clipboard provider that pastes over OSC 52 waits in vain.
- Colour queries (OSC 10 and 11) are answered with the effective theme, and Neovim follows theme changes through mode 2031 (THM-06, THM-07).

Vim knows no codes for cursor shapes or curly underlines in `xterm-256color`, and uses the kitty protocol only for terminals it knows by name. These lines in `~/.vimrc` give it all three:

```vim
if $TERM_PROGRAM ==# 'Twominal'
  set keyprotocol=xterm:kitty
  let &term = &term         " applies 'keyprotocol', and resets the codes below
  let &t_SI = "\e[6 q"      " a bar in Insert mode
  let &t_SR = "\e[4 q"      " an underline in Replace mode
  let &t_EI = "\e[0 q"      " the usual block otherwise
  let &t_Cs = "\e[4:3m"     " curly underline
  let &t_Ce = "\e[4:0m"
endif
```

## Recommended IDE Setup

- [VS Code](https://code.visualstudio.com/) + [Tauri](https://marketplace.visualstudio.com/items?itemName=tauri-apps.tauri-vscode) + [rust-analyzer](https://marketplace.visualstudio.com/items?itemName=rust-lang.rust-analyzer)

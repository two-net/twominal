# Twominal

A macOS terminal for the account's shell, usually zsh or bash. It adds a fish-style command line (suggestions, highlighting, completions, history), Vim keys, themes, and ligatures.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="tests/screenshots/dark-sample@2x.png">
  <img src="tests/screenshots/light-sample@2x.png" width="800" alt="A Twominal window showing the 16 colours, the 256-colour cube, true colour, text attributes, underline styles, ligatures, and box drawing, above a highlighted zsh command line with a history suggestion in grey and an INSERT indicator for Vim mode">
</picture>

The screenshot is a screenshot test's reference, in the reader's theme, so `capture.mjs --update` keeps it current.

Tauri v2, with Rust in `src-tauri/` and plain HTML, CSS, and JavaScript in `src/`. Building needs no Node toolchain. Requirements and acceptance tests are in [SRS.md](SRS.md).

## Develop

```sh
cargo tauri dev
```

## Build

Universal app, for Apple silicon and Intel:

```sh
rustup target add x86_64-apple-darwin    # once
cargo tauri build --target universal-apple-darwin
```

## Test

```sh
cd src-tauri && cargo test
node --test tests/js/*.test.js
```

The JavaScript tests use Node's built-in runner and live outside `src/`, so they are not shipped in the app.

Screenshots compare a release build with the images in `tests/screenshots/`. Each case uses a fresh home. A failure leaves its capture and a diff in `tests/screenshots/out/`. The run needs Screen Recording and Accessibility permission, and Increase Contrast off.

```sh
node tests/screenshots/capture.mjs
node tests/screenshots/capture.mjs --no-build plain
node tests/screenshots/capture.mjs --update
```

Performance (SRS §5.1) and fuzzing longer than a few seconds are left out of `cargo test`:

```sh
cd src-tauri && cargo test --release -- --ignored perf_
node tests/perf/measure.mjs
cd src-tauri && cargo test -- --ignored fuzz_
```

`measure.mjs` takes scenario names, `--no-build`, or `--binary PATH`. With `TWOMINAL_PERF=<file>` a release build records a real session; `node tests/perf/measure.mjs --summarize <file>` reads it. The fuzz test runs for `TWOMINAL_FUZZ_SECONDS` (60 by default). `TWOMINAL_FUZZ_SEED=<seed>` repeats one case. libFuzzer needs nightly Rust and `cargo install cargo-fuzz`:

```sh
cd src-tauri && cargo +nightly fuzz run -s none output -- -dict=fuzz/output.dict
```

## Files

| What | Where |
|---|---|
| Settings (`settings.toml`) | `$XDG_CONFIG_HOME/twominal/`, else `~/.config/twominal/` |
| History (`history.jsonl`) and app state | `~/Library/Application Support/com.two.twominal/` |
| Shell integration scripts | `shell-integration/` in that support folder |
| Crash reports | `~/Library/Logs/Twominal/` (newest 20) |

These are readable by their owner only, and Twominal puts that back if a file is opened up. Private tabs (⇧⌘N) are stored in none of them and do not reopen. On first launch Twominal can import `~/.zsh_history` and `~/.bash_history`; it only reads them.

Crash reports stay on this Mac. There is no updater, analytics, or upload. Native crashes are reported by macOS, in `~/Library/Logs/DiagnosticReports/`.

While a program reads input without echoing it, as a password prompt does, the smart command line steps aside: every key goes to the program, and nothing is suggested or stored. A paste with a line break asks before it is sent. Programs may write the clipboard, unless `advanced.allow-clipboard-writes` is off, and cannot read it. Holding ⌘ shows the real target of the link under the pointer.

## Settings

Twominal ▸ Settings… (⌘,) has every setting. A change applies to every window at once and is saved to `settings.toml`, which stores only values that differ from the defaults. Deleting a line restores that setting. An invalid value keeps its default, and a notice names it until it is fixed. Settings ▸ Advanced exports and imports the file.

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

| Key | Default | |
|---|---|---|
| `general.show-splash` | `true` | Splash at launch. |
| `general.always-show-tab-bar` | `false` | Tab bar with one tab. |
| `general.scrollback-lines` | `10000` | Lines kept, 0 to 100,000. |
| `general.visual-bell` | `true` | Flash on a bell. |
| `general.bell-sound` | `false` | Alert sound on a bell. |
| `general.announce-output` | `true` | VoiceOver reads new output. |
| `appearance.theme` | `"system"` | `"system"`, `"dark"`, or `"light"`. |
| `appearance.animations` | `"system"` | `"system"`, `"full"`, `"reduced"`, or `"off"`. |
| `appearance.smooth-cursor` | `false` | Cursor glides, with full animations. |
| `appearance.colors.dark` | `{}` | Dark theme overrides, `#rrggbb` or `#rrggbbaa`. Tokens are in `src/styles.css`. |
| `appearance.colors.light` | `{}` | The same for Light. |
| `text.font-family` | `"Cascadia Code"` | An installed monospaced font. |
| `text.font-size` | `13` | Points, 8 to 72. ⌘+, ⌘-, and ⌘0 zoom. |
| `text.line-height` | `1.2` | Times the font size, 1 to 2. |
| `text.ligatures` | `true` | Ligatures that stay on the grid. |
| `text.split-ligatures-at-cursor` | `true` | Draw a ligature apart under the cursor. |
| `text.font-features` | `{}` | OpenType tags, such as `calt = false`. |
| `command-line.enabled` | `true` | Suggestions, highlighting, completions, and history at the prompt. |
| `command-line.completion-menu-rows` | `10` | Rows shown at once, 3 to 40. |
| `command-line.history-size` | `50000` | Commands kept, 100 to 1,000,000. |
| `command-line.abbreviations` | `{}` | A name is one word of letters, digits, and `_.+,:@%-`, not starting with `-`. |
| `vim.enabled` | `true` | Vim keys on the command line. |
| `vim.start-mode` | `"insert"` | `"insert"` or `"normal"`. |
| `vim.clipboard` | `"system"` | `"system"` or `"registers"`. |
| `vim.escape-keys` | `""` | Two keys that leave Insert mode, such as `"jk"`. |
| `keyboard.left-option-key` | `"meta"` | `"meta"` or `"character"`. |
| `keyboard.right-option-key` | `"character"` | The same for the right Option key. |
| `keyboard.secure-entry` | `false` | Other apps cannot watch keys while Twominal is in front. |
| `keyboard.shortcuts` | `{}` | Menu shortcuts by action. `""` removes one. |
| `shell.path` | `""` | Absolute path, or empty for the login shell. |
| `shell.when-exits` | `"close"` | `"close"` or `"keep"`. |
| `advanced.allow-clipboard-writes` | `true` | Programs may write the clipboard. They cannot read it. |

A shortcut is modifiers and a key joined by `+`, such as `Cmd+Shift+BracketLeft`, using `Cmd`, `Ctrl`, `Alt` (or `Option`), and `Shift`. It includes ⌘, ⌃, or ⌥ unless it is a function key. Actions:

`new-window`, `new-tab`, `new-private-tab`, `close-tab`, `close-window`, `show-prev-tab`, `show-next-tab`, `move-tab-to-new-window`, `merge-all-windows`, `prev-tab`, `next-tab`, `select-tab-1` through `select-tab-9`, `move-tab-left`, `move-tab-right`, `always-show-tab-bar`, `settings`, `hide-settings-notice`, `keyboard-shortcuts`, `welcome-tour`, `secure-keyboard-entry`, `theme-system`, `theme-dark`, `theme-light`, `animations-system`, `animations-full`, `animations-reduced`, `animations-off`, `smooth-cursor`, `copy`, `select-all`, `copy-mode`, `find`, `find-next`, `find-previous`, `zoom-in`, `zoom-out`, `zoom-reset`, `font-settings`, `scroll-to-top`, `scroll-to-bottom`, `page-up`, `page-down`, `line-up`, `line-down`, `undo`, `redo`, `smart-command-line`, `smart-command-line-tab`, `vim-mode`, `clear-history`, `abbreviations`.

## Shell integration

The smart command line needs to know when zsh or bash is waiting at a prompt. Twominal writes a small script on each launch (`src-tauri/src/session/shell/`) and does not edit the user's startup files.

- zsh stays a login shell. `ZDOTDIR` points at Twominal's `.zshenv`, which restores the user's `ZDOTDIR` and `.zshenv` first.
- bash runs the script as `--init-file` and sources the usual login files itself, so it does not report itself as a login shell.

The scripts mark prompts with OSC 133 and report `PATH`, aliases, functions, and builtins, so suggestions match that shell. Other shells, including fish, start unchanged, as does every shell while the smart command line is off. In a private tab, zsh unsets `HISTFILE` and bash points it at `/dev/null`.

## Vim

Vim has no codes for cursor shapes or curly underlines in `xterm-256color`, and uses the kitty keyboard protocol only for terminals it knows by name. These lines in `~/.vimrc` give it all three:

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

## Architecture

SRS [§6](SRS.md#6-architecture-overview) is the architecture. Each component's interface is at the top of its `mod.rs`. `architecture.rs` and `tests/js/architecture.test.js` check that the code still matches this table and §6.

| Component | Backend (`src-tauri/src/`) | Page (`src/js/`) |
|---|---|---|
| App and UI | `app/` | `main`, `input`, `shortcuts`, `actions`, `tabs`, `tab-move`, `dialogs`, `find-bar`, `splash`, `overlays`, `indicators`, `notice`, `mouse`, `copy-mode`, `link-label`, `screen-reader`, `settings-window`, `settings-editors`, `settings-form` |
| Smart Command Line | `command_line/` | `command-line`, `completion-menu`, `history`, `info-panel`, `abbreviations`, `vim` |
| Session | `session/` | `keys` |
| Terminal Core | `term_core/` | `cells`, `cell-width` |
| Renderer | | `terminal-view`, `line-layout`, `glyphs`, `scroll`, `motion`, `fonts` |
| Settings and Theme | `settings/` | `appearance`, `settings-store` |
| Platform layer | `platform/` | `ipc` |
| None | `lib.rs`, `main.rs`, `perf.rs`, `fuzz.rs`, `architecture.rs` | `guard`, `perf` |

## Portability

Twominal runs on macOS 26 and later, on Apple silicon and on the Intel Macs that macOS 26 still supports. `bundle.macOS.minimumSystemVersion` in `tauri.conf.json` is macOS 26, and macOS will not open the app on an older release. The page uses anything newer only after checking that WebKit has it.

Only `platform/` knows the app is on macOS. Elsewhere the system is reached through plain Rust types. The backend is type-checked for Linux against WebKitGTK:

```sh
docker build -t twominal-linux tests/linux
docker run --rm -v "$PWD":/src:ro -v twominal-linux:/cache twominal-linux
```

## Dependencies

Each crate is here on purpose (SRS ARC-07). Several are already brought in by Tauri or `alacritty_terminal`.

| Crate | Why |
|---|---|
| `tauri`, `tauri-build` | Windows, menus, the webview, and IPC. |
| `serde`, `serde_json` | Messages to the page, and the app state file. |
| `alacritty_terminal` | Parser, grid, scrollback, reflow, and the pseudo-terminal. |
| `polling` | Wake the pseudo-terminal event loop. |
| `libc` | macOS process queries, the login shell, and the settings-file watch. |
| `toml_edit` | Read `settings.toml` and write it back with comments and layout kept. |
| `objc2`, `block2`, `objc2-foundation`, `objc2-app-kit` | The platform layer's macOS services. |
| `raw-window-handle` | Hand a window from App and UI to the platform layer. |
| `objc2-core-foundation`, `objc2-core-text` | List installed monospaced fonts. |
| `muda` (tests only) | Check that every default shortcut parses. |
| `unicode-width` (tests only) | Check command-line cell widths against the Terminal Core. |
| `libfuzzer-sys` (fuzzing only) | Fuzz the Terminal Core. Built only by the crate in `src-tauri/fuzz/`. |

## Font and icon

The default font is [Cascadia Code](https://github.com/microsoft/cascadia-code) v2407.24 in `src/fonts/`, under the SIL Open Font License 1.1 with the reserved name "Cascadia Code" (`src/fonts/CascadiaCode-LICENSE.txt`). Ship the files as released.

The app icon is generated from `src-tauri/icons/app-icon.svg`:

```sh
cd src-tauri && cargo tauri icon icons/app-icon.svg
rm -r icons/android icons/ios icons/64x64.png
```

The result is a plain `.icns`. The dark, tinted, and clear variants need Xcode's `actool`.

## IDE

[VS Code](https://code.visualstudio.com/) with [Tauri](https://marketplace.visualstudio.com/items?itemName=tauri-apps.tauri-vscode) and [rust-analyzer](https://marketplace.visualstudio.com/items?itemName=rust-lang.rust-analyzer).

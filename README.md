# Twominal

A Tauri v2 desktop app with a Rust backend (`src-tauri/`) and a plain HTML/CSS/JavaScript frontend (`src/`). Building and running it needs no Node toolchain.

## Develop

```sh
cargo tauri dev
```

## Build

```sh
cargo tauri build
```

## Test

```sh
cd src-tauri && cargo test
node --test tests/js/*.test.js
```

The JavaScript tests use Node's built-in test runner with no packages. They live outside `src/` because everything in `src/` ships inside the app.

## Dependencies

Each dependency is kept on purpose (SRS ARC-07):

| Crate | Why |
|---|---|
| `tauri`, `tauri-build` | Windows, menus, webview and IPC. |
| `serde`, `serde_json` | Data sent to the frontend and the app state file. |
| `alacritty_terminal` | Terminal Core: escape-sequence parser, grid, scrollback, reflow and damage tracking, plus the pseudo-terminal and its I/O loop. |
| `polling` | Names the poller in the pseudo-terminal traits, so the query filter (THM-07, VIM-20, VIM-22) can sit between the pseudo-terminal and the parser, and wake the event loop once a query it held output up for is answered. Already a dependency of `alacritty_terminal`. |
| `libc` | macOS process queries for window titles (foreground process, its name and directory), and the account's login shell. Already a dependency of Tauri. |
| `objc2`, `block2`, `objc2-foundation`, `objc2-app-kit` | The platform layer's macOS services: light/dark appearance, Reduce Motion and Increase Contrast with their change notifications, each window's title bar in a chosen theme, the clipboard, the user's locale, opening links and files, the alert sound, and asking before quitting while programs run. Already dependencies of Tauri. |
| `objc2-core-foundation`, `objc2-core-text` | Listing installed monospaced fonts and which real bold and italic faces each has. Already dependencies of Tauri. |
| `muda` (tests only) | Checks that every default shortcut parses. Already a dependency of Tauri. |
| `unicode-width` (tests only) | Checks that the smart command line's cell widths (`src/js/cell-width.js`) match the Terminal Core's, for every character. Already a dependency of `alacritty_terminal`. |

Gzipped manual pages are read with the system's `gzip` rather than a decompression crate. The keyboard layout, which Option-as-Meta needs, is read from the Carbon framework directly rather than through a crate.

## Bundled font

The default terminal font is [Cascadia Code](https://github.com/microsoft/cascadia-code) v2407.24 (FNT-02), in `src/fonts/`: the variable upright and italic faces from the release's `woff2/` folder, about 380 KB together. It is licensed under the SIL Open Font License 1.1 with the Reserved Font Name "Cascadia Code" (`src/fonts/CascadiaCode-LICENSE.txt`), so the files must ship exactly as released: subsetting or otherwise changing them would mean renaming the font.

## Files

| What | Where |
|---|---|
| Settings file | `$XDG_CONFIG_HOME/twominal/`, else `~/.config/twominal/` |
| History (`history.jsonl`) and app state | `~/Library/Application Support/com.two.twominal/` |
| Shell integration scripts | `~/Library/Application Support/com.two.twominal/shell-integration/` |

All are readable by their owner only. Commands from a private tab (⇧⌘N) are kept in none of them, and private tabs don't reopen after a relaunch.

On first launch, Twominal offers to import `~/.zsh_history` (or the one in `$ZDOTDIR`) and `~/.bash_history` into its history. It only reads them.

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

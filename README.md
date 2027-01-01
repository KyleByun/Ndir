# Ndir

A terminal file manager in the spirit of Korea's **Mdir III** — the DOS shell that
made file management visual with nothing but colored text.

Ndir keeps that idea: a colored file list you drive with the arrow keys, a hotkey bar
across the top, a directory tree on `F10`, and copy/move/archive operations reachable
without leaving the screen. It is written in Rust on top of
[ratatui](https://ratatui.rs) and runs in any terminal on Linux, macOS and Windows.

## Install (ready-to-run binaries)

The `bin/` folder in this repository contains prebuilt, statically linked binaries — no
Rust toolchain needed.

| File | Platform | Notes |
| --- | --- | --- |
| `bin/ndir-linux-x86_64` | Linux x86-64 | static (musl), runs on any distribution |
| `bin/ndir-windows-x86_64.exe` | Windows x86-64 | console executable, no DLLs needed |

### `ndir --install`

One command puts the binary on your `PATH` so that `ndir` works from any directory.
It copies the running binary and tells you whether the target folder is already on
`PATH`.

```sh
# Linux
curl -LO https://github.com/KyleByun/Ndir/raw/main/bin/ndir-linux-x86_64
chmod +x ndir-linux-x86_64
./ndir-linux-x86_64 --install
ndir --version        # works from any directory
```

```powershell
# Windows (PowerShell)
curl.exe -LO https://github.com/KyleByun/Ndir/raw/main/bin/ndir-windows-x86_64.exe
Move-Item ndir-windows-x86_64.exe ndir.exe
.\ndir.exe --install
ndir --version        # open a new terminal first
```

```sh
# macOS — build from source, then install
cargo build --release && ./target/release/ndir --install
```

Where the binary ends up:

| Platform | Default target | On PATH already? |
| --- | --- | --- |
| Linux | `~/.local/bin` (or `/usr/local/bin` when it is on `PATH` and writable) | usually yes |
| macOS | `~/.local/bin` (or `/opt/homebrew/bin` / `/usr/local/bin` when writable) | `~/.local/bin` needs adding |
| Windows | `%LOCALAPPDATA%\Microsoft\WindowsApps` | **yes** — Windows 10/11 ships it on the user `PATH` |

If the chosen folder is not on `PATH`, `--install` prints the exact line to add — an
`export PATH=...` for POSIX shells, or a PowerShell command that updates the *user* `PATH`
without administrator rights. Set `NDIR_BIN_DIR=/some/dir` to install somewhere else, and
run `--install` again later to upgrade in place.

**Windows without `--install`**: rename the download to `ndir.exe` and put it in any folder
that is on your `PATH`. The binary needs no DLLs and no console wrapper.

**macOS without `--install`**: build with `cargo build --release`, then either run
`./target/release/ndir` directly or copy it wherever you like.

![Main screen](docs/screenshot-1.png)

## Features

**Screen**

- Hotkey bar, Path bar, file list, status bar and action bar — the classic Mdir layout.
  The Path bar shows the full path of the entry under the cursor (`~/docs/note.txt`; on
  `..` just the folder), so you always know what is selected without moving your eyes.
  The bottom bar writes the chord once (`Ctrl`) and highlights the key letter inside the
  action word — `Ctrl Copy`, `Ctrl Move`; keys that are not in the word (`Ctrl Z` for
  compress) stay in front. On the right it shows the hidden-files toggle (`. Hidden`,
  `. [Hidden]` when on, clickable) next to NCD / QCD / Menu. The letters are yellow, and turn **red while `Ctrl` is held**
  (in terminals that report a bare `Ctrl` press)
- **2 to 4 columns** of the same directory (`Ctrl+Right` / `Ctrl+Left`), flowing top to
  bottom like the original
- Extension-based colors: directories red, executables green, batch/scripts yellow,
  archives magenta, images cyan, source files blue
- Column dividers drawn all the way down, selection bar in solid red, `*` marks on
  selected files
- Adapts from a 10×4 window up to full screen

**Files**

- Copy, move, rename, delete, mkdir — with a destination picker that remembers the last
  15 targets and lists drives
- Per-file conflict handling: overwrite, overwrite all, skip, skip all, cancel
- Copying inside the same folder auto-numbers the new file (`test.txt` → `test_2.txt`)
- Delete goes to the **system trash**; `Shift+Del` deletes permanently
- Zip archives: browse the contents, select entries with `Space`, extract only those
- Live filter (`?`), find files by name pattern (`Ctrl+F`), shell command with output popup (`/`)
- File sizes in 1000-based units (`999`, `1.0K`, `2.5M`, `1.5G`)

**Viewer, compare and servers**

- [Markdown viewer](#markdown-viewer), [JSON tree viewer](#json-viewer) and
  [syntax colors for 42 languages](#source-code-colors)
- [Side-by-side folder and file compare](#compare--alt-p), also against a server
- [SFTP servers](#servers-sftp--alt-n) in a pane next to the local list

**Navigation**

- `F10` **NCD** — a directory tree with box-drawing guides, expand/collapse, rename,
  mkdir and delete from inside the tree. With two or more drives the drive list sits
  at the top of the tree, so you pick a drive first and walk down from there
- `Shift+F` **Select folder** — opens the same tree in pick mode; `Enter` moves to the
  chosen folder
- `Tab` **Folder toggle** — the first `Tab` opens the tree so you pick the partner
  folder, afterwards every `Tab` jumps back and forth between the two folders
- `F11` / `Ctrl+Q` **QCD** — ten quick-access directory slots. `a` saves the folder you
  are in, `d` clears a slot, `Enter` jumps to a filled slot — and on an **empty** slot
  `Enter` opens the NCD picker, where `Enter` stores the chosen folder in that slot
  (no jump). `Up`/`Down` moves between slots, `Enter` jumps. The number keys jump
  straight to a slot (`1`–`9`, `0` for slot ten); an empty slot opens the picker
- `F12` **Menu** — the same operations as a menu, with check marks showing current state

![NCD directory tree](docs/screenshot-2.png)

**Keys**

- Function keys `F1`–`F9`, `Shift+F2`–`F9`, `Ctrl+F1`–`F9` run commands you register;
  pressing an empty slot opens a prompt to type one
- Command variables: `%F` selected file, `%D` current directory (shell-quoted),
  `%f` / `%d` the same without quoting — prefer `%F`/`%D`: an unquoted name can contain
  spaces or shell commands. In the server pane all four are always inserted safely
- The function-key bar paints `F3`–`F9` and `Setup` as white cells with black text, divided
  by a thin `│` one column wide; `F1`/`F2` keep the theme look. `F10`–`F12` are not repeated
  there because the bottom action bar already shows NCD / QCD / Menu
- The top bar switches to the `Shift` or `Ctrl` set while a modifier is held — only in
  terminals that actually report a bare `Shift`/`Ctrl` press (kitty protocol). Terminals
  that never send it (Ghostty, for example) leave the bar on the plain set, so nothing
  ever changes behind your back. The `[CTRL]` / `[SHIFT]` badge marks the chord once on
  the left, so the keys read `F1`…`F9` (not `C-F1`), and the badge clears as soon as the
  chord is used (`Ctrl-N`), so it never lingers after you let go
- Kitty keyboard protocol is used when available and released while an external program
  (editor, pager) runs

![Copy destination picker](docs/screenshot-3.png)

## Version rule

`MAJOR.MINOR.PATCH` (for example `0.13.1`):

| digit | goes up when | how |
| --- | --- | --- |
| `MAJOR` | you decide | `scripts/bump_version.sh major` (manual, never automatic) |
| `MINOR` | every push to GitHub | `scripts/release_push.sh` bumps it, commits it and pushes |
| `PATCH` | every release build | `scripts/build_release.sh` bumps it once for all targets |

- **The version lives in one tracked file, `VERSION`** (`MAJOR.MINOR.PATCH`). Every OS
  build reads it (never writes it), so linux/windows/macos binaries share the same number.
  Commit it along with your change.
- Release a push with `./scripts/release_push.sh` — it bumps the middle digit, commits
  `VERSION`/`Cargo.toml`/`Cargo.lock` and pushes once, so the exit code matches reality.
  `--dry-run` changes nothing. It refuses to run when the requested branch is not the one
  you have checked out (the version commit must be on the pushed branch).
- `scripts/build_release.sh` bumps the patch once, pins `NDIR_BUILD_NUM`/`NDIR_BUILD_EPOCH`
  so every target gets the same number, builds all of them, and copies only when all
  artifacts exist (a failed `cargo` aborts the script). Commit the new `VERSION` with the
  release. Numbers are handed out per working copy — one copy per machine is assumed.
- The `pre-push` hook (installed once per clone with `./scripts/install_hooks.sh`) never
  commits or pushes. It **refuses** a push whose middle (or first) digit was not raised —
  a patch-only bump is a build, not a release — and prints the command to use instead.
  Because it has no side effects, `--dry-run`, branch selection and exit codes stay honest.
- `cargo build` with nothing changed reuses the cache and produces no new binary, so the
  patch stays the same; that is not a build. `cargo check` never changes `VERSION`.
- `scripts/bump_version.sh show` prints the current version.

## Build

Rust 1.87 or newer.

```sh
git clone https://github.com/KyleByun/Ndir.git
cd Ndir
cargo build --release
./target/release/ndir
```

Optionally put it on your `PATH`:

```sh
install -Dm755 target/release/ndir ~/.local/bin/ndir
```

### Cross-compiling the release binaries

The binaries in `bin/` are built from a Linux host:

```sh
rustup target add x86_64-unknown-linux-musl x86_64-pc-windows-gnu
sudo apt install gcc-mingw-w64-x86-64      # provides x86_64-w64-mingw32-gcc and dlltool

cargo build --release --target x86_64-unknown-linux-musl   # static, any distribution
cargo build --release --target x86_64-pc-windows-gnu
cp target/x86_64-unknown-linux-musl/release/ndir bin/ndir-linux-x86_64
cp target/x86_64-pc-windows-gnu/release/ndir.exe bin/ndir-windows-x86_64.exe
```

The Windows target needs the mingw-w64 toolchain (`x86_64-w64-mingw32-dlltool` in
particular); the build stops with `error calling dlltool` when it is missing.
The macOS binary has to be built on macOS.

## Usage

```sh
ndir                 # open the current directory
ndir ~/Downloads     # open a specific directory
ndir --version       # version and build time
ndir --help          # short key reference
```

### File list

| Key | Action |
| --- | --- |
| `Up` / `Down` | previous / next file |
| `Left` / `Right` | previous / next column |
| `Home` / `End` | first / last on screen |
| `PgUp` / `PgDn` | one screen up / down |
| `Enter` | open directory, run program, view archive or text (documents open in the OS viewer). On Linux/macOS a file with the execute bit runs only when it is a shell script (`.sh` …) or starts like a program (`#!`, ELF, Mach-O); `.txt`, `.md`, `.csv`, `.json` … are always shown |
| `Space` | mark / unmark the file |
| `Backspace` / `\` | parent directory / root (`..` row also works) |
| `[` / `]` | previous / next drive |
| `Shift+D` | drives / volumes picker (Enter jumps to it) |
| letter key | jump to the next file starting with that letter |
| `Ctrl+Right` / `Ctrl+Left` | more / fewer columns (2–4) |
| `Ctrl+S` | cycle sort: Name → Ext → Size → Date |
| `Shift+N` / `E` / `S` / `T` | sort by name / ext / size / date |
| `.` / `Shift+Z` / `Shift+A` | toggle hidden files (off by default) / show hidden + attributes |
| `Tab` | jump to the paired folder (remembered between runs) |
| `Shift+G` / `Shift+L` | executables only / lowercase names |
| `Shift+-` | reverse the sort order |
| `Alt+R` | refresh this folder (also `Ctrl+Shift+R`) |
| `Ctrl+A` | select / deselect all |
| `?` | live filter (type to narrow, `Esc` clears) |
| `/` | run a shell command, result in a popup |
| `Esc` | open the menu (`Exit > Quit` asks before quitting) |

### File operations

| Key | Action |
| --- | --- |
| `Ctrl+C` | copy to a chosen directory |
| `Ctrl+M` | move (`Ctrl+W` where the terminal cannot distinguish it) |
| `Ctrl+R` | rename |
| `Ctrl+N` | new folder (type a name, `Enter`) |
| `Ctrl+T` | new empty file (type a name, `Enter`) |
| `Ctrl+D` / `Del` | move to trash |
| `Shift+Del` | delete permanently, no confirmation |
| `Ctrl+V` | view |
| `F2` | view (fixed — cannot be reassigned) |
| `Ctrl+F` | find files below this folder |
| `Alt+N` (macOS: `Ctrl+L`) | copy to a server (SFTP): pick server and folder, compare, upload |
| `Alt+F` (macOS: `Ctrl+H`) | find history — last 10 finds, `Enter` runs one again |
| `Alt+M` | find modified files — today, 1–2 weeks, 1–2 months |
| `Ctrl+Backspace` | previous directory |
| `Ctrl+X` | quit |

### Copy progress

Copy, move and delete run in a popup with a progress bar. **The bar is measured in
bytes, not in files**, so one 1.9 GB file among ten small ones immediately shows how much
of that file is already written (`784M / 3.8G (1/11 files)`), instead of sitting at 90 %
until the end. Files are copied in 1 MiB chunks with the progress refreshed several times
a second, `Esc` cancels mid-file, and permissions are preserved. Tasks that have no
useful size (moving to the trash, compressing) fall back to an item count.

### Choosing a destination folder

`Ctrl+C` (copy), `Ctrl+M` (move) and `Ctrl+E` / `e` (extract) open the destination
picker. It has two parts:

- **Top — folder tree** (same shape and keys as NCD): `Up`/`Down` move, `Right` expands a
  folder, `Left` collapses it or goes to the parent, `Home` jumps to the drives, letters
  jump to a folder. `Enter` accepts the highlighted folder.
- **Bottom — `Target:` line**: press `Tab` to move the focus there and type any path
  (`~`, relative or absolute). `Enter` uses the typed path.
- Typing does nothing while the tree has the focus, so the destination cannot change by
  accident; when `Target:` is empty it shows the folder `Enter` would use in gray.
- `Tab` switches between the two, `Esc` cancels (`Ctrl+E` returns to the file list,
  extract-from-archive returns to the archive listing).

### Windows and dialogs

| Key | Action |
| --- | --- |
| `Shift+F1` | settings (fixed, cannot be reassigned) |
| `Shift+F` | select folder (NCD pick mode) |
| `Tab` | jump between the current folder and the paired one (kept in the settings) |
| `F10` | NCD directory tree |
| `F11` / `Ctrl+Q` | QCD quick directory slots |
| `F12` | menu |
| `F1` | help |

`.` toggles hidden entries **separately** for the file list and for the folder tree —
flipping it in one leaves the other unchanged (`h` stays free for jump-to-letter).
Copying writes to a freshly created temporary file next to the target and only swaps it
in when the whole file arrived, so cancelling (`Esc`) or a write error never truncates an
existing destination nor leaves a partial file behind. A folder sitting where the new file
should go is never deleted — the copy fails with the reason instead; when the overwrite is
wanted, the old file is kept aside under a unique backup name and only removed once every
byte arrived, so a failure or cancel puts it back. A move deletes the source only when the
copy finished without a single error (an unreadable sub-folder keeps the source), and an
overwrite you approved is not asked again when the move falls back to copying. Moving keeps the same
guarantee: `rename` replaces the old entry atomically, and when it has to fall back to a
copy (another filesystem) the old entry survives until the new one is complete. Failures
are reported as `Copy failed: …` with the first few reasons, not as a cancel.

The time column is sized to its content, so the timestamp is never cut off; a long file
name takes the remaining space and ends with `…`. Move the cursor onto such a row and the
name scrolls one character every 0.3 s until the extension is visible, waits, then scrolls
back — so you can always read the whole name without widening the window.

The time column shows `26-12-14 15:04` by default; `Settings > Display > Date format`
cycles auto / `26-12-12` / `2026-12-12` / `12-12` / date only / time only. *Auto* follows the
OS short-date order (Unix runs `date +%x` under your locale; when the locale is not really
installed and it falls back to the C default, the app keeps `26-12-12`). Windows uses the
same default, and the setting accepts any chrono pattern.

The NCD window covers 85% of the screen in both directions. Windows that exist to pick
a *destination* (copy, move, extract, registering a QCD slot) open next to the cursor
instead: if the highlighted row sits in the upper half the tree grows downward from it,
otherwise it grows upward, so the list you came from stays visible. Width stays at 85%.

Inside NCD: `Up`/`Down` move, `Left` collapse or go to parent, `Right` expand,
`Enter` jump, `.` show hidden folders, `F2` rescan, `F3` change drive, `F6` rename, `F7` mkdir, `F8` delete
(`Shift+F8` permanent), `F9` directory size. `F9` runs in the background (the window keeps
responding even on `/`; `Esc` cancels) and shows a progress bar on the bottom line — bar,
percent, elapsed time and folder count, so you can decide whether to wait — and walks the
whole subtree in one pass, recording
the size of **every folder inside it** (not only the one you picked), so expanding
a sub-folder shows its size too. Results go to `ncd_sizes.json` next to `config.json`, and
each row shows its size at the right edge (`1.5M`); the saved sizes appear as soon as NCD
opens, and pressing `F9` again re-measures. Measuring is I/O-bound and fast (20 000 files in about 40 ms): the walker
uses `d_type` and skips symlinks, the index is a tab-separated file loaded once into
memory at start-up (later NCD opens do no file I/O at all), and it is rewritten through a
temp file plus rename so a crash never leaves it half-written. When the machine has two or more drives
each drive is a top-level row (`Home` jumps to them); in pick mode (`Shift+F`, `Tab`)
`Enter` moves to the selected folder and `Esc` cancels.

The destination picker (copy / move / extract) uses the same tree, so the same keys work
there: `F2` rescan, `F3` change drive, `F6` rename, `F7` mkdir, `F8` delete, `F9` size —
you can create or tidy a folder without leaving the picker, and it comes back with the
new entry selected. `Esc` returns to the screen that opened the picker (the archive
listing, when you came from there) even after you created or deleted a folder.
The current folder (and its ancestors) cannot be deleted; the picker then stays open
and shows the reason on its bottom line. Deleting runs in the background (`Esc` cancels)
and the summary reports how many were removed and how many failed; failed paths and their
causes are listed in a result window on top of the picker. Cancelling still reports how
many were deleted and any errors seen so far; a target that is already gone is skipped,
while a permission error counts as a failure.

Inside the archive viewer: `Space` marks an entry, `a` marks all, and `e` extracts the
marked entries (or everything when nothing is marked). Extraction asks for the target
folder first — `Enter` extracts, `Esc` returns to the archive listing. When a file with the
same name exists, extraction asks before overwriting it, like copy and move.

`Ctrl+Z` compresses the marked files (or the current one) into a single zip. A box in
the middle of the screen shows the archive name taken from the first item, editable
before `Enter` starts the job. `Ctrl+E` on a `.zip` entry extracts that archive: the
folder picker appears, `Enter` extracts, `Esc` returns to the file list.

### Find files (Ctrl+F)

`Ctrl+F` searches everything below the current folder, in the background:

- **Name pattern** — `*.log`, `report*`, `*.txt;*.md` (semicolons separate alternatives,
  matching is case-insensitive; a fragment without wildcards matches as a substring).
- **Search inside files** — tick the box (`Tab` to the box, `Space` to toggle) and type
  the text to look for. Results then show `path:line  <line text>` for every matching
  line (up to 50 lines per file, 4 MB per file, binary files skipped).
- The box shows `Name :` for the pattern, the `Search inside files` box, `Text :` (only
  while the box is ticked) and `Folder:` (where the search starts).
- `Tab` / `Shift+Tab` (or `Up`/`Down`) move between the fields, `Enter` starts the
  search, `Esc` closes the box.
- In the results `Up`/`Down`/`PgUp`/`PgDn` move, `Enter` goes to that file's folder and
  selects it, `Esc` closes the list. The search stops as soon as you leave the list.
- Every search is remembered: `Alt+F` lists the **last 10** finds with the time,
  the number of hits and the condition (pattern and/or text). `Enter` runs the chosen
  one again; older entries beyond ten are dropped automatically. The list is stored in
  the config file, so it survives a restart. `Alt+F` reaches the app in every terminal;
  `Ctrl+Shift+F` is accepted too when the terminal reports the Shift bit (on macOS, where
  `Option` may not arrive as `Alt`, `Ctrl+H` is the one shown in `File > Find history`).
  The same dialog opens from **`F12` > File > Find history**.

### Find modified files (Alt+M)

`Alt+M` (or **`F12` > File > Find modified files**) lists the files changed recently below a folder.

- **Where**: the folders marked with `Space`; with none marked, the folder under the cursor; with the
  cursor on a file (or on `..`), the current folder. The folders below are searched, except the skipped ones (see `Space` below).
- **Period**: `Today`, `Last 1 week`, `Last 2 weeks`, `Last 1 month` or `Last 2 months`. Each starts at
  00:00 of the day shown beside it.
- `Space` in that window switches skipping of `.git`, `node_modules`, `target` and Python cache folders
  (on at first).
- The result shows each folder with its files below it, newest first, with **size, modified and created
  time**. Created is `-` where the file system does not record it.
- `Enter` views the file and `Esc` in the viewer returns to the list; `Esc` in the list closes it.
- Local folders only. Symbolic links are not followed, and the list stops at 20,000 files.
- **git check**: when `git` is installed and the folder is in a git repository, `G` in that window turns
  `git check` on or off. When it is on, the period is ignored and the result lists the files that
  **differ from the last commit**: `M` changed, `A` added, `D` deleted, `R` renamed, `?` new (not yet
  added). Files ignored by `.gitignore` are left out. When it cannot be used, the reason is shown instead.
  - `Enter` compares the file side by side: the local file as it is now on the left, the last commit on the
    right. The top line shows when the local file was modified, and when the commit was made with the first
    line of its message. `F3` / `F4` go to the next / previous difference and `Esc` returns to the list.
  - The commit side cannot be changed. `←` puts a line of the commit back into the file, and `Esc`
    asks before saving.

### Viewer

`F2` (fixed) or `Ctrl+V` opens the built-in viewer; `Enter` opens text files in it as
well.

- Text files are shown line by line with a line-number bar on the left (dark gray
  background, white numbers aligned right).
- The mouse wheel scrolls three lines at a time. With the network window open, the viewer
  under the pointer scrolls, whichever pane has the focus.
- When a match, or the text you were reading before `F2`, is far along a long line, only
  that line is shown shifted. `Left`/`Right` then move that line, and `Home` goes to the
  start of the file and undoes any sideways scroll.
- `F2` keeps the current match on screen when it was visible before switching.
- Binary files (NUL bytes, control characters or broken UTF-8) open as a hex dump:
  offset, sixteen hex bytes, then the printable characters. Files above 4 MB are shown
  from the first 4 MB with a truncation note.
- `Ctrl+F` opens a search box in the middle of the screen. Lowercase queries ignore
  case, queries containing an uppercase letter match exactly (smart case).
- Matches are colored in the text (all matches magenta, the current one on a red bar)
  and the footer shows `n of m`. `F3` jumps to the next match, `F4` (or `Shift+F3` in
  terminals that report it) to the previous one, and both wrap around. `Ctrl+F` reopens
  the box with the last query.
- Why `F4`: Ubuntu's default terminal sends `Shift+F3` as `CSI 1;2R`, which is
  byte-identical to a cursor-position response, so the event library drops it. `F4`
  works in every terminal; `Shift+F3` also works in terminals with the kitty keyboard
  protocol (Ghostty, kitty, WezTerm).

#### Markdown viewer

Markdown files (`.md`, `.markdown`, `.mdown`, `.mkd`, `.mdx`) open formatted to the
width of the window: headings, lists and task lists, tables, code blocks, quotes,
`[!NOTE]`-style callouts, links and emphasis. `F2` inside the viewer switches between
the formatted view and the source with line numbers. Code is not wrapped, so use
`Left`/`Right` for long lines. Search looks at the text on screen, so switch to the source to find
Markdown markers or a phrase that wraps. Files above 2 MB, or ones that would become
far too long when formatted, open as source only. Server files
work the same way.

| Formatted | Source (`F2`) |
| --- | --- |
| ![Formatted Markdown](docs/markdown-formatted.png) | ![Markdown source](docs/markdown-source.png) |

#### JSON viewer

JSON files (`.json`, `.jsonc`, `.geojson`, `.webmanifest`, `.ipynb`, and one value per
line in `.jsonl`/`.ndjson`) open as a tree. `Up`/`Down` move, `Right` opens an object or
array (again: its first item), `Left` closes it or goes to the parent, `Enter`, `Space` or
a click toggles, `+` opens everything and `-` closes everything. `Left`/`Right` on a long
value and `Shift+Left`/`Shift+Right` anywhere scroll sideways. `F2` switches to the plain
text and back, keeping your place and what was open. Search also looks inside closed
items and opens them. Key order, repeated keys and numbers are shown as written; comments
and trailing commas are accepted. A file that is not valid JSON, or has more than a
million items, opens as text with the reason at the bottom.

| Tree | Plain text (`F2`) |
| --- | --- |
| ![JSON tree](docs/json-tree.png) | ![JSON as text](docs/json-text.png) |

#### Source code colors

**42 languages** are colored:

| Group | Languages |
| --- | --- |
| Systems | C, C++, Objective-C, Rust, Go, Zig, Swift |
| JVM / .NET | Java (Groovy, Gradle), Kotlin, Scala, C# |
| Scripting | Python, Ruby, PHP, Perl, Lua, R, Julia, Elixir |
| Web | JavaScript (JSX), TypeScript (TSX), HTML (Vue, Svelte), CSS, SCSS (Less, Sass) |
| Game / app / functional | GDScript (Godot), Dart, Haskell |
| Shell | sh/bash/zsh, fish, PowerShell, Batch (.bat, .cmd) |
| Data and config | JSON, YAML, TOML, INI (.conf, .env, .properties), XML (SVG, plist), SQL, Protocol Buffers |
| Build and infrastructure | Makefile, CMake, Dockerfile, Terraform (HCL) |

| What | Color |
| --- | --- |
| Keywords | magenta, bold |
| Functions | yellow |
| Types, keys and attribute names | light cyan |
| Strings | green |
| Comments | gray, italic |
| Numbers and constants | light red |
| Decorators, macros, preprocessor | dark yellow |
| Variables (`$x`, node paths) | light blue |

The language is chosen by the file name, or by the `#!` line when there is no extension.
The file compare (`Alt-P`) uses the same colors, for Markdown too; Markdown keeps its source
lines there. On highlighted lines the colors are paler so they stay readable.
Coloring is based on the text alone, so unusual syntax can be colored wrong. Lines over
20,000 bytes are left plain. The exact shades depend on your terminal's palette.

| Rust | Python |
| --- | --- |
| ![Rust in the viewer](docs/code-rust.png) | ![Python in the viewer](docs/code-python.png) |
| **TypeScript** | **HTML + CSS + JavaScript** |
| ![TypeScript in the viewer](docs/code-typescript.png) | ![HTML + CSS + JavaScript in the viewer](docs/code-html.png) |
| **GDScript (Godot)** | **C++** |
| ![GDScript (Godot) in the viewer](docs/code-gdscript.png) | ![C++ in the viewer](docs/code-cpp.png) |

### Compare — Alt-P

`Alt-P` (macOS `Ctrl-P`) compares two folders or two files side by side. Put the cursor on
a folder or file, press `Alt-P`, then pick the one to compare it with.

- **Folders**: the two trees are lined up row by row. `≠` marks different items, red is the
  newer side, blue (`+` / `-`) exists on one side only. A `=` in the middle means the two are the same.
  `Enter` or `Right` expands a folder.
- **Two local folders** are compared by file **contents**. A text file that differs only in CR
  line ends counts as the same. A progress window is shown meanwhile; `Esc` cancels.
- **Copying**: `Right` / `Left`, or a click on the `→` / `←` arrows in the middle, copies the
  item to the other side after a confirmation. `Alt+Right` / `Alt+Left` copies a whole folder.
- **Several files or folders**: mark them with `Space` and press `Ctrl-C` (or `Right` / `Left`). `Ctrl-C`
  copies from the focused side to the other one; `Tab` changes the side. Nothing marked means
  the item under the cursor.
- **While copying**, the compare stays open and shows which file is being copied
  (`File 2 of 5`), how much of that file is done and the total. `Esc` cancels. The list is
  refreshed in place afterwards.
- **Files**: `Enter` on a file opens a line-by-line diff. `F3` / `F4` jump between the
  differences, `Right` / `Left` copy the current line, and `Esc` asks before saving.

Folder compare:

![Folder compare](docs/compare-folder.png)

Copying one file to the other side:

![Copy confirmation in the folder compare](docs/compare-copy.png)

File compare:

![File compare](docs/compare-file.png)

The same screens work with a server; see [Servers](#servers-sftp--alt-n) for that and for all
the details.

### Servers (SFTP) — Alt-N

Connect to a server over SFTP and work with it next to your local files: browse, view, edit,
copy, move, rename, delete and compare. In short:

1. Register the server once in **Settings > Network** (`Shift-F1`).
2. Press `Alt-N` (macOS `Ctrl-L`) and pick the server.
3. The server's files open in their own pane. `Tab` switches panes, `Ctrl-C` copies and
   `Ctrl-M` moves to the other pane.

![Server list](docs/network-servers.png)

![Network window beside the local list](docs/network-window.png)

**Comparing with the server**: select a local file or folder, press `Alt-P`, select its
counterpart in the server pane and press `Enter`. For folders an options window opens first
(`Space` switches an option, `Enter` starts):

| Option | At first | Meaning |
|---|---|---|
| Skip log folders: log, logs | on | leaves out every folder named `log` or `logs`, without reading it |
| Skip temp folders: tmp, temp | on | the same for folders named `tmp` or `temp` |
| Skip `*.log` files | on | |
| Skip `*.txt` files | on | |
| Skip Node folders | on | `node_modules`, `.next`, `.nuxt`, `.svelte-kit`, `.turbo`, `.parcel-cache` |
| Skip Rust folders | on | `target` |
| Skip Python folders | on | `__pycache__`, `.venv`, `venv`, `site-packages`, `.tox`, `.nox`, `.pytest_cache`, `.mypy_cache`, `.ruff_cache` |
| Skip Node/Python output folders | off | `dist`, `build` |
| Skip Java/Kotlin folders | off | `build`, `target`, `out`, `.gradle` |
| Skip C/C++ folders | off | `build`, `cmake-build-debug`, `cmake-build-release`, `CMakeFiles` |
| Skip C# folders | off | `bin`, `obj` |
| Skip Dart/Flutter folders | off | `build`, `.dart_tool` |
| Skip Godot folders | off | `.godot`, `.import` |
| Compare file contents | off | off: size and modified time only. On: contents, as for two local folders |

The build folders are the ones each language creates when it builds, runs or installs packages. They
are matched by name only, so any other folder named `target` is left out too: switch that line off to
compare it. Names that are often your own folders, such as `dist`, `build` and `bin`, are off at first.
A name listed in two lines is skipped when either is on.

Upper and lower case are the same (`LOG`, `a.TXT`). Items you marked yourself are never skipped,
only what is inside marked folders. Skipped files are also left out when you copy a folder from
the compare window, and its bottom line says what was skipped.

**Contents and the index**: comparing contents downloads the server files, so the first run can
be slow. The hash (SHA-256) of each file is kept in a hidden folder on this computer,
`.compare/<user@server_port>/<folder>/` in the settings folder; nothing is written to the server or
to the compared folders. Next time a file whose size and modified time are unchanged is not
downloaded again. A server file changed without changing either of them is therefore not noticed;
delete the `.compare` folder to read everything again.

**Comparing only selected items**: mark files or folders with `Space` in the local list, in the
server pane, or in both, and press `Alt-P`. There is no counterpart to pick: everything marked is
put in one list and compared by name between the two open folders. For example, folder `A` marked
locally and file `B` marked on the server gives a list with `A` and `B` only.

![Picking the server folder to compare with](docs/network-pick.png)

Folder compare, local on the left and server on the right. `Right` uploads an item, `Left`
downloads it. `c` compares **contents** and marks each file `=` or `≠` in place; nothing is copied.
It compares the files and folders selected with `Space` (even those that look the same), or every
file that is not the same when nothing is selected:

![Local folder compared with a server folder](docs/network-compare-folder.png)

File compare with the copy on the server. Edits to the right side are uploaded when you save:

![Local file compared with a server file](docs/network-compare-file.png)

The details:

- `F12` > **Tools** > **Network servers** (or `Alt-N`, macOS `Ctrl-L`) opens the **network
  window** — the same as the key. To register servers, open **Settings > Network**
  (`Shift-F1` → Network, or `F12` > Tools > Settings). The pane starts
  with a `[ + Add server ]` button and below it the registered servers. `Enter` (or a
  click) opens the server dialog. The fields follow the auth choice: Name, Host, Port,
  User, Auth (`agent` / `key` / `password`), Remote dir always; `agent` and `key` also
  show **Key file**, while **password** hides Key file and shows Password + Save password
  instead. On the Key file field `Enter` opens a picker with the private keys found in
  `~/.ssh` (only files whose first line is a private-key header, `BEGIN … PRIVATE KEY` —
  certificates and public keys are skipped), plus `(auto)` (leave it empty and try
  `id_ed25519`, `id_ecdsa`, `id_rsa` in that order) and `(type a path…)` for another path.
  `.pem` private keys (for example AWS Lightsail `LightsailDefaultKey-*.pem`) work too —
  type the full path in the Key file field (RSA and ECDSA PEM keys are supported).
  A path already in the config (even outside `~/.ssh`, or written with `~`) stays in the
  list and is selected, so pressing `Enter` again never clears it. A short hint for the
  chosen auth method is shown at the bottom of the dialog. `s` saves — it connects once
  first, records the host-key fingerprint and only saves when that test passed — then
  returns to the Settings > Network server list (Esc does the same); `t` tests without
  saving. In the pane: `n` add, `e` edit, `d` delete, `t` test, `i` imports the Host
  aliases of `~/.ssh/config`.
- **`Alt-N`** (macOS: **`Ctrl-L`**) opens a **network window** docked beside the local list: on the **right** when
  the screen is wide enough (120+ columns), otherwise at the **bottom**. First pick the
  server and type user/password when the server uses password auth (skipped while the
  password is in the vault); after connecting the window appears and the local file list
  stays visible and usable. A server that is **this machine** (`localhost`, a loopback
  address, this computer's name or one of its own addresses) is refused with a `Same
  machine — … (already in the local list, not connected)` notice — no connection is made,
  because both panes would show the very same files. The pane with the focus has a red cursor bar, the
  other one a nearly black bar. `Tab` switches the keyboard focus between the local list and
  the network window (`Alt-N` also focuses the window). The window is a **remote file list**
  in the same style as the local one (name, size, time, and the same 2–4 column layout —
  `Ctrl-Left`/`Ctrl-Right` changes both panes). It uses the **same keys as the local list**,
  applied to the remote folder: `Enter` on a folder opens it (on a file it views it),
  `Backspace` or the `..` row goes up (the cursor lands on the folder you just left, both
  in the local and the remote list), `Left`/`Right` move by column, `Home`/`End`/`PgUp`/
  `PgDn` move, `.` toggles hidden files (in both lists at once), `Space` marks an item, `Ctrl-A` marks/unmarks all,
  a letter jumps to the next name starting with it, `/` types a path to jump to, `F2`/`Ctrl-V` views the selected file, `F1`–`F9` (also with
  Shift/Ctrl) run the configured hotkeys — with the server pane focused a hotkey that uses
  `%f`/`%F` on a remote file downloads it to a temp file, runs the command (e.g.
  `nano %F`) and uploads it back when the content changed — `Shift-D` opens the server's
  drive/volume list and `Shift-F` a server folder tree to move the pane, `Ctrl-R` renames,
  `Ctrl-N`/`Ctrl-K` makes a folder, `Ctrl-D`/`Del` deletes (a `Confirm delete` popup like the
  local dialogs: `Enter`/`y` yes, `Esc`/`n` no; marked items are deleted
  one after another, like the local list — the cursor item only when nothing is marked;
  until the queue finishes **all input is locked**, in both panes — keyboard, mouse clicks
  on the bars, and Ctrl-X quit — so no local input window opens and no copy/move between
  the panes can start; if any item fails a
  `Delete failed` window lists every path with its reason after the list reloads, on top
  of an open window without replacing it; closing it with Esc or a right-click restores
  that window),
  `Ctrl-T` makes an empty
  file, `Ctrl-S` cycles the sort (Name > Ext > Size > Date) and `Shift-N`/`E`/`S`/`T`/`-` set it —
  the local list and the server list always share one sort order, whichever pane you change it in —, `Ctrl-O`/`F10`/`F11`/`F12` open
  the menu/NCD/QCD (local panes), `Ctrl-Q` opens QCD, `Ctrl-X` quits, and `Esc` closes the
  window (it is disconnected). The home folder cannot be renamed or deleted. Commands the
  server cannot do — Compress (`Ctrl-Z`), Extract (`Ctrl-E`), Find (`Ctrl-F`) — show a
  `… — local list only (Tab to local)` notice in the window's status line. The built-in
  viewer (`F2`/`Ctrl-V`) opens **inside the pane it belongs to** (local list → left/local
  pane, server list → server pane), replacing that pane's list while the other pane stays
  visible; `Tab` moves between the panes (each keeps its own viewer) and `Esc` closes the
  viewer of the focused pane.
- **`Ctrl-C`** copies between the panes: without the network window it is the normal local
  copy; with the window open it copies the **focused pane's** selection (marked items, or
  the item under the cursor) to the **other pane's current folder** — local → server uploads
  into the remote folder, and (with the network window focused) remote → local downloads
  into the local folder. A single selected folder is copied under its own name. Before an
  upload (or move) starts, a Yes/No box lists the items to upload and the target remote
  folder — nothing is sent until you press `Enter`/`y` (`Esc`/`n` cancels). If a file with the
  same name already exists on the server the box warns you beforehand, and during the
  upload each overwrite still asks first: Overwrite / Overwrite all / Skip / Skip all /
  Cancel. Only the selected
  items are collected (a selected file is copied without scanning the other folders beside
  it), and the remote list reloads when a transfer finishes so new files and sizes appear at
  once. A selected file
  that can no longer be read is listed as a failure with its reason instead of being dropped
  silently — every such file is shown, in a scrollable window after the transfer.
- **`Ctrl-M`** (and `Ctrl-W`) **moves** between the panes the same way and in the same two
  directions: each source file is removed only after its upload/download was verified
  (skipped, failed or cancelled items keep their source), and folders left empty by the
  move are pruned — only when the destination folder really exists (a folder that could not
  be created or a cancelled move keeps its source). A source that is the same real file as
  the destination (same machine or a mount alias) is never removed, and the summary reports
  `source(s) kept`.
- **`Alt-P`** (macOS: **`Ctrl-P`**, shown as `C-P Compare` in the bottom bar, always shown)
  compares. With the network
  window open it compares the selected file or folder with one you pick on the **other
  side**: press `Alt-P` in the focused pane, the focus moves to the other pane (its title
  turns into `Pick counterpart`), select a file for a file (or a folder for a folder) and
  press `Enter` — a mismatched kind is refused with a message, `Esc` cancels. If anything
  is marked with `Space` on either side, only the marked items are compared, at once. With the
  network window closed it compares the selected local item with another local item, and
  **both cases start with the NCD folder picker**: on a folder, pick the folder to compare
  with and press `Enter` (`Compare Folder`) — the two folders are compared; on a file, the
  picker opens as `Compare <name> — pick folder` — move into a folder, press `Enter` to
  open it, and the file list opens as a **tall window on the side opposite the source
  cell** — measured from where the highlighted file actually sits on screen — so the source
  file is never covered. On narrow screens its width shrinks to the free space beside the
  source cell (a 60-column screen uses only the opposite half); it falls back to a centered
  popup only when neither side has room. The file list is sorted **by name (alphabetical,
  case-insensitive)**, shows the size, jumps to the matching file when you type its first
  letter (typing the same letter again moves on to the next match; moving the cursor or
  toggling hidden files resets that chain, like the main list), and `.` toggles hidden
  files (it starts with the main list's hidden setting, so even a folder with only
  dot-files can be used). The source file itself is not listed.
  `Enter` compares the picked file. A file–file compare opens
  a **side-by-side diff view** (left = local, right = the other file; different lines are
  highlighted in red, the current hunk in orange, lines present on one side only are
  hatched; the **cursor bar** moves line by line with `Up/Down` and scrolls only when it
  leaves the visible page, like the folder compare (the left bar is blue, the right bar
  magenta); the **bottom two rows show the full text of the cursor line** — left above,
  right below, in the same blue/magenta — across the whole window width so a long line
  that is cut off in the side-by-side panes can still be read. Between the panes is a
  **three-cell strip divided by vertical lines**: `│ → │ =·≠ │ ← │` — the left cell is
  the copy-right arrow, the middle cell says `=` (same line) or `≠` (different line;
  `?` when uncertain), the right cell is the copy-left arrow. The **arrows appear only
  on different lines**; identical lines have no arrows. Clicking an arrow with the mouse
  copies that line, and the keys still work: **`Right` (`→`) copies the cursor line to
  the right, `Left` (`←`) copies it to the left** (a line that exists on one side only
  is inserted on the other side and the diff is recomputed at once, but nothing is
  written to disk yet). `Esc` with edits asks
  `Save changes to <file>?` — yes writes it, no leaves the file untouched; if **both**
  sides were edited you are asked once for the left and then once for the right (a local
  file is written in place, a remote one is uploaded). No edits: `Esc` closes at once
  (and returns to the folder compare if that is where the file was opened). `F3` jumps to
  the next difference, `F4` to the previous one). A CR at the end
  of a line is ignored: a CRLF line and an LF line with the same text are the **same line**
  (the CRLF one still shows `␍`, and the footer says so when only CRs differ). A copied line
  takes the line ending of the file it goes into. Everything else is compared byte-for-byte —
  a missing final newline shows `∎` and invalid UTF-8 bytes are
  shown as `\xNN` instead of being lost — so `hello\n` vs `hello` and 0x80 vs
  0x81 are reported as differences. The text is escaped so different bytes never look the
  same: a tab shows `\t` (not spaces), `\` shows `\\` (so a literal `\x80` is `\\x80`
  while the byte 0x80 is `\x80`), and a real `␍`/`∎` character shows `\u{240d}`/`\u{220e}`
  so it cannot be mistaken for a line ending. Files with NUL bytes show an identical/differ
  notice instead. If a file is so different that the comparison budget runs out, the block
  is shaded grey with a `?` divider as uncertain (the current hunk is a lighter grey, never
  the change orange) and its own yellow line above the footer says `⚠ comparison limited`
  even at 80 columns — equal lines are never reported as changed, and a one-sided row in
  that block is marked uncertain instead of "local only"/"remote only". A
  folder–folder compare runs the full tree compare in a **two-pane Beyond-Compare style
  window**: the left half lists the local items (mark · name · size · modified), the right
  half the remote items, aligned on the same rows. Colours say what changed: the side with
  the **newer modified date is red** (`L` local newer, `R` remote newer; for a size-only
  difference the later date decides, and if the dates match both sides are red with `≠`),
  an item that exists on **one side only is blue** (`+` local only, `-` remote only), a
  file-vs-folder mismatch is light magenta with `!`, and identical items stay grey. Folders
  are a tree: each starts **collapsed** with a `▸` arrow — press `Enter` (or `Right`) on a
  folder to expand it (`▾`), `Enter` again (or `Left`) to collapse it, `Left` on a collapsed
  row jumps to its parent. Hidden entries (any name starting with `.`) are **hidden by
  default**; `.` toggles them. Folder rows are red-toned: an unchanged folder is **dark red**,
  a folder whose contents changed is **bright red**, and a folder that exists on one side
  only is blue like an added file. Put the cursor on a file and press `Enter` to open a
  **file compare** (the side-by-side diff of the two copies); `Esc` returns to the folder
  compare with the fold state and selection kept, and the row shows what the file compare found:
  `=` when nothing differs (a different date or CR line ends do not count), `≠` when something does,
  also after you edited and saved. Between the two panes is a **three-cell
  strip divided by vertical lines**: `│ → │ =·≠ │ ← │` — left cell the copy-right arrow,
  middle `=` (same) or `≠` (different), right cell the copy-left arrow. The **arrows show
  only on rows whose content/size/type really differ** (one side only, size differs, type
  differs, or a folder holding such a change) — a file whose **modification time alone**
  differs is drawn in the newer-side red with `L`/`R` but is *not* treated as a different
  file: its middle cell stays `=` with no arrows. A matching row can still be copied —
  **select it with `Space`** (a `*` mark appears, as in the main list) and its arrows
  appear. Clicking an arrow with the mouse copies that item; the keys work as well: on a file
  row `Right` (`→`) copies the file to the right and `Left` (`←`) copies it to the left
  (`Alt+Right` / `Alt+Left` does the same for a folder row and its whole tree). Each copy
  asks `Copy → <item> to <dest>?` in a **confirmation box drawn on top of the compare
  window** (the compare stays visible behind it — it is not closed while you answer) and
  is applied right away — local folders are copied directly, a remote folder is uploaded
  or downloaded. The compare window **stays open the whole time**: the progress box is drawn
  over it and the result is refreshed in place with the fold state and selection kept (marks
  of files that are now the same are cleared). One side holds the keyboard focus (the left/local side at first;
  **`Tab`** moves it to the other side): the focused side's cursor bar is drawn **bright**
  in the current selection colour and its header is white, while the unfocused side's
  cursor bar is drawn in **dark red** and its header grey. The list moves the cursor inside the
  visible page without scrolling and only scrolls once the cursor leaves it (down at the
  bottom, up at the top). When both folders are local, the header row shows the two full
  folder paths instead of `LOCAL` / `REMOTE`. `c` compares the
  contents of the files that are on both sides — those selected with `Space`, a selected folder
  meaning everything in it; with nothing selected, only the files that are not the same (all of them
  when the compare was opened on chosen items) — and updates the list in place: same contents become `=`, a CR-only difference included; `Esc` stops it and keeps the
  list — and `a` uploads every local file to the compared remote folder. To upload only some files,
  mark them with `Space` and press `Ctrl-C`. `Esc` closes the window (and
  `Esc` while the compare is still running cancels it). Folders that could not be read are
  never dropped silently: the window shows a yellow `… not read or followed — press w for
  details: …` line, **`w`** opens the full list of every unreadable path with its reason
  (re-wrapped for the window width each time it is drawn, scrollable, spaces in paths kept
  exactly), and the summary repeats the count and the paths. Links to files are transferred
  and compared as the file they point to. Links to folders are not followed (they could loop),
  and they are listed there too, together with broken links.
- A file is never put in the place of a folder with the same name, in either direction: the
  transfer reports `a folder with that name already exists` and leaves the folder alone.
- Every upload and download writes `.{name}.ndir-part` (plus `.ndir-part.meta` with the
  original size and mtime) and only swaps it to the real name once the size checks out — the
  previous file is never deleted first, so a failed or cancelled transfer leaves it untouched.
  An interrupted upload keeps the part file and the next run resumes at that offset — but
  only after the part's bytes are compared with the same prefix of the local file; a part
  from a different source (or one whose content changed) is discarded and sent again.
  Overwrite conflicts ask first: Overwrite / Overwrite all / Skip / Skip all / Cancel.
  Empty (0-byte) files are uploaded too. If the 3-step swap cannot restore the old file
  after a failure, the error names the backup (`.<name>.ndir-bak-<pid>`) and keeps it.
- Auth: **agent** uses the keys already loaded in your ssh-agent (`ssh-add ~/.ssh/id_ed25519`
  once; Linux/macOS `SSH_AUTH_SOCK`, Windows `\\.\pipe\openssh-ssh-agent` or Pageant) — the
  agent signs the challenge, no password and no key file are needed; when the agent has
  no accepted key, the Key file is tried if set, otherwise the default `~/.ssh` keys
  (`id_ed25519`, `id_ecdsa`, `id_rsa`). **key** uses a private key
  file (`~/.ssh/id_ed25519` / `id_ecdsa` / `id_rsa` by default; any path such as a `.pem`
  private key file also works). **password** uses the user's password.
  Host keys are checked against `~/.ssh/known_hosts` and against the fingerprint saved
  with the server; a changed fingerprint refuses to connect. An **unknown** host key stops
  before authentication and opens a dedicated confirmation screen that shows the whole
  `SHA256:` fingerprint (wrapped; the server fields are hidden there): `y` trusts it and
  `n` cancels. If the window is too small to display the entire fingerprint, only a
  "resize" note is shown and `y` is refused — you can never trust a key you could not
  read. The Alt-N flow asks with a Yes/No box that applies the same rule (Enter/`y` is
  ignored until the whole fingerprint fits). Nothing is sent to a server whose key you
  have not accepted.
- `servers.json` holds host/port/user/key file and the host-key fingerprint only.
  Passwords are not stored unless **Save password** is on; then they are encrypted with
  AES-256-GCM into `secrets.vault`, keyed by a random 32-byte `vault.key` (both 0600,
  next to `config.json`). That protects the files, not the account — the key lives beside
  the vault. Without it the password is kept in memory for the session only.

### Settings

`Shift+F1` opens the settings dialog: display options, the color theme (24 slots,
16 colors each), hotkey slots, font guidance and the About box. `Left`/`Right` move
the focus between the menu and the settings pane, `Up`/`Down` move inside the focused
pane, and `Enter` opens the selected menu entry or changes the selected setting
(`Del` resets a hotkey). Everything — theme, hotkeys, recent targets, QCD slots — is
stored in one file:

```
~/.config/ndir/config.json      # or $XDG_CONFIG_HOME/ndir/config.json
```

Windows and macOS use the platform config directory.

## Notes and limits

- Archives: **zip only**, built in. `rar`, `7z`, `lzh` and friends are not supported.
- Delete uses the system trash (`trash` crate). Set `delete_to_trash` to `false` to make
  plain delete permanent.
- `Ctrl+M` is indistinguishable from `Enter` in terminals that do not implement the kitty
  keyboard protocol; `Ctrl+W` always works for move.
- On macOS, `F11`/`F12` are system volume keys, so `Ctrl+Q` opens QCD and `Ctrl+O` opens
  the menu. The top and bottom bars show `C-Q` / `C-O` for that reason.
- On macOS, `Alt` means the `Option` key. If the keyboard layout is not a U.S. one (Korean,
  for example), Ghostty's `macos-option-as-alt` defaults to `false`, so `Option+N` types a
  special character and `Alt-N` (network servers), `Alt-P`, `Alt-R`, `Alt-F`, `Alt-M` never arrive.
  Set `macos-option-as-alt = true` in Ghostty's config and reload it. Without that,
  `Esc` → `Tools` → `Network servers` opens the server list from the menu.
- In macOS Terminal.app, `Option` is not sent as `Alt` unless per-profile
  **Use Option as Meta Key** is enabled (Settings → Profiles → Keyboard). With it off,
  `Option+N` produces a special character and `Alt-N`/`Alt-P`/`Alt-R`/`Alt-F`/`Alt-M` never arrive.
  Enable it and restart Terminal.
- Some terminals (Ghostty, for instance) never deliver a bare `Shift`/`Ctrl` press. The
  bar then stays on the plain set; it does **not** guess from key combinations
  (that guess was removed because it changed the bar on ordinary Ctrl shortcuts).
- Under the kitty keyboard protocol's "report all keys" mode a shifted key arrives as
  its unshifted character plus `Shift` (`Shift+8` → `8`+Shift). Ndir maps the US-layout
  shifted symbols back (`8`→`*`, `/`→`?`, `;`→`:` …) **only while a text field is open**
  (Find, Filter, command, rename) and drops that mode there too, so typing `*.log` in the
  Find dialog's Name field works in Ghostty. Browsing is left untouched, and the mapping
  assumes a US layout. In the file list, `Shift+/` is handled directly as the Filter key
  (the plain `/` opens the command line).
- SFTP transfers run one file at a time with pipelined writes (up to 16 requests in
  flight, 32 KiB packets). Several files in parallel is not implemented yet; a single
  large file already fills the link.
- SFTP has no download direction yet (server to local) — upload, remote management and
  compare are in; download is planned on the same engine.
- Tested on Linux (Wayland, Ghostty). Windows and macOS are cross-checked by
  `cargo check` only — the code paths exist but are unverified in a real session.
- A terminal font whose Hangul glyphs are exactly twice as wide as the Latin ones
  (D2Coding, for example) keeps columns aligned; see `docs/` notes in the commit log.

## Author

**Kyle Byun** — <byunhy69@gmail.com>

- Homepage: <https://geeknnerd.com/>
- GitHub: <https://github.com/KyleByun/Ndir>

`About` inside Ndir lists the same information — click a highlighted line to open it (the
window stays open).

## License

MIT.

---

# Ndir (한국어)

**Mdir III** 를 그리워하는 사람을 위한 터미널 파일 관리자입니다. DOS 시절 색깔 있는
텍스트만으로 파일을 관리하게 해 주던 그 화면을, 이제 리눅스·macOS·윈도우의 터미널에서
그대로 씁니다. Rust와 [ratatui](https://ratatui.rs)로 만들어 빠르고, 별도 런타임 없이
단일 실행 파일로 동작합니다.

## 설치 (바로 실행할 수 있는 실행 파일)

저장소의 `bin/` 폴더에 미리 빌드된, 의존성 없는 실행 파일이 들어 있습니다. Rust를 설치하지
않아도 됩니다.

| 파일 | 플랫폼 | 비고 |
| --- | --- | --- |
| `bin/ndir-linux-x86_64` | 리눅스 x86-64 | 정적 링크(musl) — 배포판 관계없이 실행 |
| `bin/ndir-windows-x86_64.exe` | 윈도우 x86-64 | 콘솔 실행 파일, DLL 필요 없음 |

### `ndir --install`

한 번 실행하면 바이너리를 `PATH` 에 넣어, 어느 디렉토리에서나 `ndir` 로 실행됩니다.
실행 중인 파일을 복사하고, 대상 폴더가 이미 `PATH` 에 들어 있는지 알려 줍니다.

```sh
# 리눅스
curl -LO https://github.com/KyleByun/Ndir/raw/main/bin/ndir-linux-x86_64
chmod +x ndir-linux-x86_64
./ndir-linux-x86_64 --install
ndir --version        # 어느 디렉토리에서나 실행
```

```powershell
# 윈도우 (PowerShell)
curl.exe -LO https://github.com/KyleByun/Ndir/raw/main/bin/ndir-windows-x86_64.exe
Move-Item ndir-windows-x86_64.exe ndir.exe
.\ndir.exe --install
ndir --version        # 새 터미널을 열고 확인
```

```sh
# macOS — 소스에서 빌드한 뒤 설치
cargo build --release && ./target/release/ndir --install
```

설치 위치:

| 플랫폼 | 기본 대상 | PATH 포함 |
| --- | --- | --- |
| 리눅스 | `~/.local/bin` (`/usr/local/bin` 이 PATH 에 있고 쓰기 가능하면 그쪽) | 대부분 이미 포함 |
| macOS | `~/.local/bin` (`/opt/homebrew/bin`, `/usr/local/bin` 이 쓰기 가능하면 그쪽) | `~/.local/bin` 은 추가 필요 |
| 윈도우 | `%LOCALAPPDATA%\Microsoft\WindowsApps` | **기본 포함** — 윈도우 10/11 사용자 PATH |

선택한 폴더가 `PATH` 에 없으면 `--install` 이 그대로 붙여 넣을 줄을 출력합니다. POSIX
셸이면 `export PATH=...`, 윈도우면 관리자 권한 없이 **사용자 PATH** 를 바꾸는 PowerShell
명령입니다. 다른 곳에 설치하려면 `NDIR_BIN_DIR=/some/dir` 을 지정하고, 나중에 업그레이드할
때도 `--install` 을 다시 실행하면 됩니다.

**`--install` 없이 윈도우에서**: 받은 파일을 `ndir.exe` 로 이름을 바꿔 `PATH` 에 있는
폴더에 두면 됩니다. DLL 이나 별도 래퍼가 필요 없습니다.

**`--install` 없이 macOS 에서**: `cargo build --release` 로 빌드한 뒤
`./target/release/ndir` 를 직접 실행하거나 원하는 곳에 복사하세요.

![메인 화면](docs/screenshot-1.png)

## 주요 기능

**화면**

- 기능키 바, Path 바, 파일 목록, 상태줄, 액션 바로 이어지는 Mdir식 레이아웃.
  Path 바는 **커서가 있는 항목의 전체 경로**(`~/docs/note.txt`, `..` 줄에서는 폴더 경로만)를
  보여 줍니다 — 시선을 옮기지 않고도 무엇이 선택됐는지 알 수 있습니다.
  액션 바 오른쪽에는 숨김 표시 토글(`. Hidden`, 켜지면 `. [Hidden]`, 클릭 가능)이
  NCD / QCD / Menu 옆에 있습니다.
  하단 바는 조합키를 한 번만 쓰고(`Ctrl`) 동작 이름 안의 핫키 글자를 강조합니다 —
  `Ctrl Copy`, `Ctrl Move`. 이름에 없는 키(압축 `Z` 등)는 앞에 붙습니다. 핫키 글자는
  노란색이고, **`Ctrl` 을 누르고 있으면 붉은색**으로 바뀝니다(단독 `Ctrl` 입력을 보내는
  터미널에서만)
- 한 디렉토리를 **2~4칸**으로 나눠 위에서 아래로 흐르게 표시 (`Ctrl+→` / `Ctrl+←`)
- 확장자별 색상 — 디렉토리 빨강, 실행 파일 초록, 배치/스크립트 노랑, 압축 자주,
  이미지 하늘, 소스 파랑
- 칸 구분선은 목록 바닥까지, 선택 막대는 진한 빨강, 선택한 파일은 `*` 표시
- 10×4 크기부터 전체 화면까지 알아서 맞춰 그립니다

**파일**

- 복사·이동·이름 변경·삭제·디렉토리 생성
- 복사/이동 대상 창에서 **최근 대상 15개**와 드라이브를 고르거나 경로를 직접 입력
- 같은 이름이 있으면 덮어쓰기 / 모두 덮어쓰기 / 건너뛰기 / 모두 건너뛰기 / 취소
- 같은 폴더로 복사하면 이름을 자동으로 붙입니다 (`test.txt` → `test_2.txt`)
- 삭제는 **시스템 휴지통**으로. `Shift+Del`은 확인 없이 즉시 영구 삭제
- zip 압축 파일은 목록을 보고, `Space`로 골라 **지정한 항목만** 풀 수 있습니다
- 실시간 필터(`?`), 이름 무늬로 파일 찾기(`Ctrl+F`), 셸 명령과 결과 팝업(`/`)
- 파일 크기는 1000 단위로 `999`, `1.0K`, `2.5M`, `1.5G` 처럼 표시

**뷰어, 비교, 서버**

- [마크다운 뷰어](#마크다운-뷰어), [JSON 트리 뷰어](#json-뷰어),
  [42개 언어 색 구분](#코드-색-구분)
- [폴더·파일 나란히 비교](#비교compare--alt-p) — 서버와도 비교합니다
- [SFTP 서버](#서버sftp--alt-n)를 로컬 목록 옆 창에서 사용

**이동**

- `F10` **NCD** — `├─ └─ │` 연결선이 있는 디렉토리 트리. 펼치기/접기, 이름 변경,
  생성, 삭제까지 트리 안에서 처리. 드라이브가 2개 이상이면 트리 최상단에 드라이브
  목록이 나와, 드라이브를 먼저 고르고 그 아래로 내려가며 폴더를 고릅니다
- `Shift+F` **폴더 선택** — 같은 트리를 선택 모드로 열어 `Enter` 로 그 폴더로 이동
- `Tab` **폴더 토글** — 처음 누르면 트리가 열려 짝이 될 폴더를 고르고, 그 다음부터는
  `Tab` 한 번에 두 폴더 사이를 오갑니다
- `F11` / `Ctrl+Q` **QCD** — 자주 쓰는 디렉토리 10개를 지정해 두고 바로 이동.
  `a` 는 지금 폴더를 그 칸에 지정, `d` 는 칸을 지움. 폴더가 있는 칸에서 `Enter` 는 그리로
  이동하고, **비어 있는 칸**에서 `Enter` 를 누르면 NCD 가 열려 폴더를 고르면 그 칸에
  저장됩니다(이동하지 않음). `↑`/`↓` 로 칸을 옮기고 `Enter` 로 이동.
  숫자 키로도 바로 갈 수 있습니다(`1`~`9`, 10번은 `0`) — 비어 있으면 폴더 선택이 열립니다
- `F12` **메뉴** — 같은 기능을 메뉴로. 현재 상태가 `[x]` 로 표시됩니다

![NCD 디렉토리 트리](docs/screenshot-2.png)

**키**

- `F1`~`F9`, `Shift+F2`~`F9`, `Ctrl+F1`~`F9` 에 명령을 등록해 실행합니다.
  비어 있는 자리를 누르면 바로 입력창이 열려 등록할 수 있습니다
- 명령 안에서 `%F`(선택한 파일), `%D`(현재 디렉토리)는 셸 인용까지 붙여 치환되고,
  `%f` / `%d` 는 인용 없이 치환됩니다. 파일 이름에 공백이나 셸 명령이 들어 있을 수 있으니
  `%F`/`%D` 를 쓰세요. 서버 창에서는 넷 다 항상 안전하게 넣습니다
- 상단 기능키 바는 `F3`~`F9` 와 `Setup` 만 **흰 바탕 + 검은 글씨** 칸으로 칠하고, 칸 사이는
  **얇은 `│` 한 칸**으로 나눕니다. `F1`·`F2` 는 테마 색 그대로이고, `F10`~`F12` 는 하단 액션
  바에 이미 있어 상단에서 뺐습니다
- `Shift` 나 `Ctrl` 을 누르고 있는 동안 상단 바가 그 조합의 등록 목록으로 바뀝니다.
  단, **단독 modifier 입력을 실제로 보내 주는 터미널**(키티 프로토콜)에서만입니다.
  보내지 않는 터미널(Ghostty 등)에서는 기본 목록 그대로 있습니다. 조합은 왼쪽
  `[CTRL]`/`[SHIFT]` 배지로 한 번만 알려 주므로 키는 `C-F1` 대신 `F1` 로 표시되고,
  조합키를 실제로 쓰면(`Ctrl-N`) 배지가 바로 사라져 손을 뗀 뒤에도 남지 않습니다
- 외부 편집기를 실행하는 동안에는 키티 키보드 프로토콜을 잠시 해제해, nano 같은
  프로그램에서 `Ctrl+X` 가 깨지지 않습니다

![복사 대상 선택](docs/screenshot-3.png)

**복사 진행률**

복사·이동·삭제는 진행 창에서 막대로 보여 줍니다. **막대는 파일 갯수가 아니라 용량 기준**이라,
작은 파일 9개에 1.9GB 파일 하나가 섞여 있어도 그 파일이 쓰이는 동안
`784M / 3.8G (1/11 files)` 처럼 실제로 옮긴 양이 계속 올라갑니다(예전처럼 90%에서 멈춰
있지 않습니다). 파일은 1MiB 씩 나눠 복사하며 진행률을 초당 여러 번 갱신하고, `Esc` 로
복사 도중에 취소할 수 있으며, 파일 권한도 그대로 옮깁니다. 용량을 셀 수 없는 작업
(휴지통 이동, 압축)은 항목 갯수로 표시합니다.

**대상 폴더 고르기**

`Ctrl+C`(복사)·`Ctrl+M`(이동)·`Ctrl+E`/`e`(압축 풀기)에서 열리는 창은 두 부분입니다.

- **위 — 폴더 트리**: NCD 와 같은 모양·조작입니다. `↑`/`↓` 이동, `→` 펼치기,
  `←` 접기·부모로, `Home` 드라이브 목록, 글자키 빨리찾기. `Enter` 는 지금 폴더로 시작합니다.
- **아래 — `Target:` 줄**: `Tab` 으로 포커스를 옮긴 뒤 경로(`~`, 상대, 절대)를 입력하고
  `Enter` 를 누르면 그 경로로 시작합니다.
- 트리에 포커스가 있는 동안에는 글자를 눌러도 `Target` 이 바뀌지 않습니다. `Target` 이
  비어 있으면 `Enter` 가 쓸 폴더를 회색으로 보여 줍니다.
- `Tab` 으로 두 곳을 오가고, `Esc` 는 취소입니다(목록에서 연 경우 목록으로, 압축 내용에서
  연 경우 그 화면으로 돌아갑니다).
- **NCD 와 같은 기능키**: `F2` 다시 읽기, `F3` 드라이브, `F6` 이름 변경, `F7` 폴더 생성,
  `F8` 삭제(`Shift+F8` 영구 삭제), `F9` 크기. 트리에서 폴더를 만들거나 정리한 뒤 고르기 창이
  새 항목을 선택한 채로 다시 열립니다. 압축 내용 보기에서 연 경우, 그 안에서 폴더를
  만들거나 지운 뒤에도 `Esc` 는 원래의 압축 보기 화면으로 돌아갑니다.
- 현재 폴더(또는 그 조상)는 지울 수 없고, 그럴 때는 창을 닫지 않고 이유를 하단에 보여 줍니다.
- 삭제는 백그라운드에서 처리되며(`Esc` 로 취소), 끝나면 결과를 하단에 `Delete done: 2 item(s)`
  처럼 보여 줍니다. 일부만 지워졌으면 `partial`, 지우지 못한 항목이 있으면 실패 경로와
  원인을 결과 창에 보여 줍니다. 취소해도 그때까지 지운 수와 이미 난 오류는 함께 알립니다 —
  이미 사라진 대상은 건너뛰고 권한 오류는 실패로 셉니다.

## 버전 규칙

`MAJOR.MINOR.PATCH` (예: `0.13.1`):

| 자리 | 언제 오르나 | 방법 |
| --- | --- | --- |
| `MAJOR` | 사람이 정할 때 | `scripts/bump_version.sh major` (수동, 자동 증가 없음) |
| `MINOR` | **GitHub 에 push 할 때마다** | `scripts/release_push.sh` 가 올리고 커밋한 뒤 push |
| `PATCH` | **릴리스 빌드마다** | `scripts/build_release.sh` 가 모든 타깃에 한 번만 올림 |

- **버전은 추적되는 파일 하나(`VERSION`, `MAJOR.MINOR.PATCH`)** 에 있습니다. 모든 OS 빌드가
  이 값을 **읽기만** 하므로 linux/windows/macos 바이너리가 같은 번호를 가집니다. 변경 시
  함께 커밋하세요. `build.rs` 는 더 이상 번호를 올리지 않습니다(`cargo check` 로도 불변).
- 릴리스 push 는 `./scripts/release_push.sh` — 가운데 자리를 올리고 `VERSION`/`Cargo.toml`/
  `Cargo.lock` 을 커밋한 뒤 **한 번만** push 합니다(종료 코드가 실제 결과와 일치).
  `--dry-run` 은 아무것도 바꾸지 않으며, 요청한 브랜치가 현재 체크아웃과 다르면 거절합니다.
- `scripts/build_release.sh` 는 패치를 한 번 올려 `NDIR_BUILD_NUM`/`NDIR_BUILD_EPOCH` 로
  고정한 뒤 모든 타깃을 빌드하고, 산출물이 모두 있을 때만 `bin/` 으로 복사합니다
  (`cargo` 가 실패하면 즉시 중단). 새 `VERSION` 은 릴리스와 함께 커밋하세요. 번호는 작업
  복사본 하나를 기준으로 매깁니다(기계마다 복사본 하나를 가정).
- `pre-push` 훅(클론마다 `./scripts/install_hooks.sh` 로 설치)은 커밋도 push 도 하지
  않습니다. **가운데(또는 첫) 자리가 올라 있지 않은 push 를 거절**하고 대신 쓸 명령을
  안내합니다 — patch 만 올린 것은 릴리스가 아니라 빌드이기 때문입니다. 부작용이 없으므로
  `--dry-run`·브랜치 선택·종료 코드가 모두 정직합니다.
- 바뀐 것이 없는데 `cargo build` 를 다시 실행하면 캐시를 쓰므로 새 바이너리가 아닙니다 —
  패치 번호도 그대로인 것이 맞습니다.
- `scripts/bump_version.sh show` 로 지금 버전을 볼 수 있습니다.

## 빌드

Rust 1.87 이상이 필요합니다.

```sh
git clone https://github.com/KyleByun/Ndir.git
cd Ndir
cargo build --release
./target/release/ndir
```

`PATH` 에 넣어 두려면:

```sh
install -Dm755 target/release/ndir ~/.local/bin/ndir
```

### 배포 바이너리 크로스 빌드

`bin/` 의 바이너리는 리눅스에서 빌드합니다.

```sh
rustup target add x86_64-unknown-linux-musl x86_64-pc-windows-gnu
sudo apt install gcc-mingw-w64-x86-64      # x86_64-w64-mingw32-gcc, dlltool 제공

cargo build --release --target x86_64-unknown-linux-musl   # 정적 링크, 배포판 무관
cargo build --release --target x86_64-pc-windows-gnu
cp target/x86_64-unknown-linux-musl/release/ndir bin/ndir-linux-x86_64
cp target/x86_64-pc-windows-gnu/release/ndir.exe bin/ndir-windows-x86_64.exe
```

윈도우 타겟은 mingw-w64 툴체인(특히 `x86_64-w64-mingw32-dlltool`)이 필요하고, 없으면
`error calling dlltool` 로 빌드가 멈춥니다. macOS 바이너리는 macOS 에서 빌드해야 합니다.

## 실행

```sh
ndir                 # 현재 디렉토리 열기
ndir ~/Downloads     # 특정 디렉토리 열기
ndir --version       # 버전과 빌드 시각
ndir --help          # 간단한 키 안내
```

### 파일 목록

| 키 | 동작 |
| --- | --- |
| `↑` / `↓` | 위/아래 파일 |
| `←` / `→` | 왼쪽/오른쪽 칸 |
| `Home` / `End` | 화면 처음 / 끝 |
| `PgUp` / `PgDn` | 한 화면 위 / 아래 |
| `Enter` | 디렉토리 열기, 프로그램 실행, 압축·텍스트 보기. Linux·macOS 에서 실행 권한이 있는 파일은 셸 스크립트(`.sh` 등)이거나 프로그램 머리말(`#!`, ELF, Mach-O)이 있을 때만 실행하고, `.txt`·`.md`·`.csv`·`.json` 등은 항상 내용을 보여 줍니다 |
| `Space` | 파일 선택(마킹) |
| `Backspace` / `\` | 상위 디렉토리 / 루트 (`..` 행도 같은 동작) |
| `[` / `]` | 이전 / 다음 드라이브 |
| `Shift+D` | 드라이브(볼륨) 선택 창 — Enter 로 이동 |
| 문자키 | 그 글자로 시작하는 다음 파일로 이동 |
| `Ctrl+→` / `Ctrl+←` | 칸 수 늘리기 / 줄이기 (2~4) |
| `Ctrl+S` | 정렬 순환: 이름 → 확장자 → 크기 → 날짜 |
| `Shift+N` / `E` / `S` / `T` | 이름 / 확장자 / 크기 / 날짜로 정렬 |
| `.` / `Shift+Z` / `Shift+A` | 숨김 항목 표시 토글(기본은 숨김) / 숨김 + 속성 표시 |
| `Tab` | 짝 폴더로 이동 (다음 실행에도 기억) |
| `Shift+G` / `Shift+L` | 실행 파일만 / 소문자 표시 |
| `Shift+-` | 정렬 순서 뒤집기 |
| `Alt+R` | 현재 폴더 다시 읽기 (`Ctrl+Shift+R` 도 동작) |
| `Ctrl+A` | 전체 선택 / 해제 |
| `?` | 실시간 필터 (입력하는 대로 좁혀지고 `Esc` 로 해제) |
| `/` | 셸 명령 실행, 결과는 팝업으로 |
| `Esc` | 메뉴 열기 (종료는 `Exit > Quit`) |

### 파일 작업

| 키 | 동작 |
| --- | --- |
| `Ctrl+C` | 복사 |
| `Ctrl+M` | 이동 (`Ctrl+W` 는 어느 터미널에서나 동작) |
| `Ctrl+R` | 이름 변경 |
| `Ctrl+N` | 새 폴더 (이름 입력 후 `Enter`) |
| `Ctrl+T` | 새 빈 파일 (이름 입력 후 `Enter`) |
| `Ctrl+D` / `Del` | 휴지통으로 이동 |
| `Shift+Del` | 확인 없이 즉시 영구 삭제 |
| `Ctrl+V` | 보기 |
| `F2` | 보기 (고정 — 다른 키로 바꿀 수 없음) |
| `Ctrl+F` | 이 폴더 아래에서 파일 찾기 |
| `Alt+N` (macOS: `Ctrl+L`) | 서버(SFTP)로 복사: 서버·폴더 선택 → 비교 → 업로드 |
| `Alt+F` (macOS: `Ctrl+H`) | 찾기 기록 — 최근 10건, `Enter` 로 다시 실행 |
| `Alt+M` | 최근 수정된 파일 찾기 — 오늘, 1~2주, 1~2달 |
| `Ctrl+Backspace` | 이전 디렉토리 |
| `Ctrl+X` | 종료 |

### 창과 대화상자

| 키 | 동작 |
| --- | --- |
| `Shift+F1` | 설정 (고정, 다른 키로 바꿀 수 없음) |
| `Shift+F` | 폴더 선택 (NCD 선택 모드) |
| `Tab` | 현재 폴더와 선택해 둔 폴더를 오가기 |
| `F10` | NCD 디렉토리 트리 |
| `F11` / `Ctrl+Q` | QCD 빠른 디렉토리 |
| `F12` | 메뉴 |
| `F1` | 도움말 |

`.` 는 숨김 항목 표시를 **파일 목록과 폴더 트리에서 따로** 바꿉니다(한쪽을 바꿔도 다른
쪽은 그대로, `h` 는 빨리찾기로 남습니다). 복사는 대상 옆에 **새로 만든** 임시 파일에 먼저
쓰고 완주했을 때만 갈아 끼우므로, `Esc` 로 취소하거나 쓰기가 실패해도 기존 대상이 잘리지
않고 부분 파일도 남지 않습니다. 대상 자리에 폴더가 있으면 그 폴더를 지우지 않고 이유를
알려 실패합니다(덮어쓰기를 원하면 기존 파일을 고유한 백업 이름으로 옮겨 두었다가 모든
바이트가 도착한 뒤에만 지우므로, 실패·취소 시 원래대로 돌아옵니다). 이동도 같습니다 — `rename` 은 원자적으로 갈아 끼우고, 다른 파일시스템이라
복사로 넘어간 경우에는 새 내용이 완성될 때까지 기존 대상이 그대로 남습니다. 원본은
오류 없이 다 복사됐을 때만 지우고(못 읽는 하위 폴더가 있으면 원본 유지), 이동에서
승인한 덮어쓰기는 복사 경로로 넘어가도 다시 묻지 않습니다. 실패는
`Copy cancelled` 가 아니라 `Copy failed: …` 와 원인 몇 줄로 보고됩니다.

압축 풀기와 폴더 비교의 복사가 기존 파일을 덮어쓸 때는 파일을 갈아 끼우지 않고 그 파일에
**써 넣습니다** — 소유자와 ACL 이 남습니다. 새 내용을 임시 파일에 다 받고 옛 내용을 `.bak` 파일에
복사해 둔 뒤에 쓰므로, 오류가 나거나 취소·종료해도 옛 내용과 권한으로 되돌립니다(그만큼 빈 공간이
더 필요합니다). 되돌리지 못하면 `.bak` 파일의 위치를 알립니다. 쓰는 도중 프로그램이 강제로 꺼지면
옛 내용은 같은 폴더의 `.이름.ndir-숫자-숫자.bak` 에 남습니다. 비교 복사에서 권한을 바꿀 수 없는
파일(다른 사용자 소유 등)은 덮어쓰지 않고 실패로 알립니다.

시간 칸은 내용에 맞춰 폭을 잡으므로 시각이 잘리지 않습니다. 이름이 길면 남는 폭만 쓰고
`…` 로 줄어듭니다. 그 줄에 커서를 두면 파일명이 **0.3초에 한 글자씩** 왼쪽으로 흐르며
확장자까지 보여 준 뒤, 잠시 멈췄다가 다시 오른쪽으로 돌아옵니다 — 창을 넓히지 않고도
전체 이름을 읽을 수 있습니다.

시간 칸은 기본 `26-12-14 15:04` 이고, `설정 > Display > Date format` 에서 auto / `26-12-12` /
`2026-12-12` / `12-12` / 날짜만 / 시각만 을 돌려 고릅니다. *auto* 는 OS 의 짧은 날짜 순서를
따릅니다(Unix 는 로케일에 따른 `date +%x`; 로케일이 실제로 설치되지 않아 C 기본값으로
떨어지면 `26-12-12` 유지). Windows 도 같은 기본값을 쓰며, 설정 값은 chrono 형식이라
원하는 형식을 직접 넣어도 됩니다.

NCD 창은 화면의 상하·좌우 85% 를 차지합니다. 복사·이동·압축 풀기·QCD 칸 등록처럼
**목적지 폴더를 고르는 창**은 커서 옆에 붙어 뜹니다 — 고른 줄이 화면 위쪽에 있으면 그
아래로, 아래쪽에 있으면 그 위로 열려서 원래 목록이 가려지지 않습니다(좌우는 85% 그대로).

NCD 안에서는 `↑`/`↓` 이동, `←` 접기·부모로, `→` 펼치기, `Enter` 이동,
`.` 숨김 폴더 표시 토글(기본은 숨김, 하단 안내에 현재 상태가 나옵니다), `F2` 다시 읽기, `F3` 드라이브 전환, `F6` 이름 변경, `F7` 생성, `F8` 삭제
(`Shift+F8` 은 영구 삭제), `F9` 디렉토리 크기. `F9` 는 **백그라운드**에서 재므로 `/` 처럼
큰 트리에서도 화면이 멈추지 않고, 하단에 **진행 바**(막대·진행률·경과 시간·폴더 수)가 나와
기다릴지 말지 판단할 수 있습니다. `Esc` 로 취소합니다. 고른 폴더의 하위 트리를
**한 번의 순회**로 훑어 **그 안의 모든 폴더 크기**를 함께 잽니다(고른 폴더만이 아니라 하위 폴더도).
결과는 `config.json` 옆의 `ncd_sizes.json` 에 저장되고, 줄 오른쪽 끝에 크기가 표시됩니다
(`1.5M`). 그래서 하위 폴더를 펼치면 그 크기도 바로 보이고, NCD 를 다시 열어도 유지됩니다. 저장된 크기는 NCD 를 열 때 바로 표시되고, `F9` 를 다시 누르면 새로 잽니다.
측정은 빠릅니다(파일 2만 개 약 40ms) — `d_type` 으로 종류를 읽고 심볼릭 링크는 건너뜁니다.
인덱스는 탭 구분 파일로 시작할 때 한 번만 메모리에 읽어 두므로 이후 NCD 열기·펼치기는
파일을 다시 읽지 않고, 저장은 임시 파일에 쓴 뒤 rename 해서 중간에 깨지지 않습니다. 드라이브가 2개 이상이면 드라이브마다
최상단 항목이 생기고(`Home` 으로 바로 위로), 선택 모드(`Shift+F`, `Tab`)에서는
`Enter` 가 그 폴더로 이동, `Esc` 가 취소입니다.

압축 보기 안에서는 `Space` 로 항목을 지정하고 `a` 로 전체 지정, `e` 로 지정한 항목만
(지정이 없으면 전체) 풉니다. 풀기 전에 대상 폴더를 묻고, `Enter` 면 풀고 `Esc` 면
압축 내용 화면으로 돌아옵니다. 같은 이름의 파일이 있으면 복사·이동처럼 덮어쓸지 묻습니다.

`Ctrl+Z` 는 지정한 파일들(없으면 현재 파일)을 zip 하나로 묶습니다. 화면 가운데 입력
상자에 첫 항목 이름에서 딴 압축 파일 이름이 채워지고, 고친 뒤 `Enter` 를 누르면
압축이 시작됩니다. 목록에서 `.zip` 을 고르고 `Ctrl+E` 를 누르면 그 압축을 풀 폴더를
묻고, `Enter` 면 풀고 `Esc` 면 파일 목록으로 돌아옵니다.

### 파일 찾기 (Ctrl+F)

`Ctrl+F` 는 현재 폴더 아래 전체를 백그라운드에서 찾습니다.

- **이름 무늬** — `*.log`, `report*`, `*.txt;*.md` 처럼 씁니다(세미콜론은 OR, 대소문자
  무시, 와일드카드가 없는 조각은 부분 문자열).
- **파일 안 문자열 찾기** — `Tab` 으로 체크박스로 가 `Space` 로 켜고 문자열을 넣습니다.
  그러면 결과가 `경로:줄번호  줄 내용` 으로 나옵니다(파일당 50줄, 파일 크기 4MB 까지,
  이진 파일은 건너뜀).
- 상자에는 `Name :`(무늬), `Search inside files` 체크박스, `Text :`(체크했을 때만),
  `Folder:`(찾기 시작 위치)가 나옵니다.
- `Tab` / `Shift+Tab`(또는 `Up`/`Down`)으로 칸 이동, `Enter` 로 찾기 시작, `Esc` 로 닫기.
- 결과 목록에서 `Up`/`Down`/`PgUp`/`PgDn` 이동, `Enter` 는 그 파일이 있는 폴더로 가서
  파일을 골라 줍니다, `Esc` 는 목록을 닫습니다. 목록을 닫으면 찾기도 멈춥니다.
- 찾기는 모두 기록됩니다. `Alt+F` 를 누르면 **최근 10건**이 시행 시각·찾은 갯수·
  조건(무늬와/또는 문자열)과 함께 뜨고, 고른 항목에서 `Enter` 를 누르면 그 찾기를 다시
  실행합니다. 10건을 넘은 기록은 자동으로 지워지며, 기록은 설정 파일에 저장되어
  다시 실행해도 남습니다. `Alt+F` 는 어느 터미널에서나 전달되고, Shift 비트를 알려 주는
  터미널에서는 `Ctrl+Shift+F` 도 함께 동작합니다(macOS 에서는 `Option` 이 `Alt` 로 오지
  않는 터미널이 있어 `File > Find history` 에 `Ctrl+H` 로 표시됩니다).
  **`F12` > File > Find history** 메뉴로도 열립니다.

### 최근 수정된 파일 찾기 (Alt+M)

`Alt+M`(또는 **`F12` > File > Find modified files**)은 폴더 아래에서 최근에 바뀐 파일을 찾습니다.

- **찾는 곳**: `Space` 로 표시한 폴더들. 표시가 없으면 커서가 있는 폴더, 커서가 파일(또는 `..`) 위에 있으면
  현재 폴더입니다. 건너뛰기로 한 폴더(아래 `Space`)를 빼고 그 아래를 모두 찾습니다.
- **기간**: `Today`(오늘), `Last 1 week`(1주일), `Last 2 weeks`(2주일), `Last 1 month`(1달),
  `Last 2 months`(2달). 옆에 보이는 날짜의 0시부터입니다.
- 그 창에서 `Space` 는 `.git`, `node_modules`, `target`, Python 캐시 폴더를 건너뛸지 정합니다(처음에는 켜짐).
- 결과는 폴더와 그 아래 파일을 최근 것부터 보여 주며, **크기·수정일·생성일**이 나옵니다. 파일 시스템이
  생성일을 기록하지 않으면 `-` 입니다.
- `Enter` 로 내용을 보고, 뷰어에서 `Esc` 를 누르면 목록으로, 목록에서 `Esc` 를 누르면 바깥으로 나옵니다.
- 로컬 폴더에서만 찾습니다. 심볼릭 링크는 따라가지 않고, 파일 20,000개에서 멈춥니다.
- **git check**: `git` 이 설치되어 있고 그 폴더가 git 저장소 안이면, 그 창에서 `G` 로 `git check` 를 켜고
  끕니다. 켜면 기간은 쓰지 않고 **마지막 커밋과 달라진 파일**을 보여 줍니다: `M` 고침, `A` 추가, `D` 지움,
  `R` 이름 바뀜, `?` 새 파일(아직 git 에 넣지 않음). `.gitignore` 에 적힌 파일은 빠집니다. 쓸 수 없으면
  그 까닭이 대신 보입니다.
  - `Enter` 로 나란히 비교합니다. 왼쪽이 지금 로컬 파일, 오른쪽이 마지막 커밋입니다. 맨 윗줄에 로컬 파일의
    수정 시각과, 커밋한 시각·커밋할 때 적은 내용의 첫 줄이 보입니다. `F3` / `F4` 로 다음 / 이전 차이로 가고, `Esc` 로 목록에 돌아옵니다.
  - 커밋 쪽은 고칠 수 없습니다. `←` 는 커밋의 줄을 지금 파일로 되돌리며, `Esc` 를 누르면 저장할지 묻습니다.

### 뷰어

`F2`(고정) 또는 `Ctrl+V` 로 내장 뷰어를 엽니다. `Enter` 도 텍스트 파일은 뷰어로
엽니다.

- 텍스트 파일은 줄마다 왼쪽 라인번호 바와 함께 보여 줍니다(진한 회색 바탕, 흰 숫자를
  오른쪽 정렬).
- 마우스 휠로 세 줄씩 스크롤합니다. 네트워크 창이 열려 있으면 포커스와 상관없이 마우스가
  올라간 쪽 뷰어가 움직입니다.
- 검색 결과나 `F2` 를 누르기 전에 보던 글자가 긴 줄의 먼 곳에 있으면 그 줄만 옆으로 넘겨
  보여 줍니다. 이때 `Left`/`Right` 는 그 줄을 움직이고, `Home` 은 파일 처음으로 가면서
  옆으로 넘긴 것도 되돌립니다.
- `F2` 로 전환할 때 화면에 보이던 현재 검색 결과는 바뀐 화면에서도 보입니다.
- 이진 파일(NUL 바이트·제어문자·깨진 UTF-8)은 hex 덤프로 보여 줍니다. 오프셋, 16바이트
  16진수, 출력 가능 문자 순서입니다. 4MB 를 넘는 파일은 앞 4MB 만 보여 주고 잘렸다고
  알립니다.
- `Ctrl-F` 는 화면 가운데에 검색 입력창을 띄웁니다. 소문자만 입력하면 대소문자를
  무시하고, 대문자가 섞이면 정확히 일치하는 것만 찾습니다(스마트 케이스).
- 찾은 글자는 색으로 표시되고(모든 결과는 자홍색, 현재 결과는 빨간 바탕의 흰 글자),
  하단에 `n of m` 이 나옵니다. `F3` 은 다음 결과, `F4`(또는 Shift-F3을 보내는
  터미널에서는 `Shift+F3`)는 이전 결과이며 양 끝에서 순환합니다. `Ctrl-F` 를 다시 열면
  마지막 검색어가 채워져 있습니다.
- `F4` 를 함께 둔 이유: 우분투 기본 터미널은 `Shift+F3` 을 `CSI 1;2R` 로 보내는데,
  이는 커서 위치 응답과 바이트가 같아 이벤트 라이브러리가 버립니다. `F4` 는 모든
  터미널에서 동작하고, `Shift+F3` 은 kitty 키보드 프로토콜을 쓰는 터미널(Ghostty,
  kitty, WezTerm)에서 동작합니다.

#### 마크다운 뷰어

마크다운 파일(`.md`, `.markdown`, `.mdown`, `.mkd`, `.mdx`)은 창 폭에 맞춰 정리해서
보여 줍니다. 제목, 목록과 할 일 목록, 표, 코드 블록, 인용, `[!NOTE]` 같은 알림 상자,
링크, 강조를 지원합니다. 뷰어 안에서 `F2` 를 누르면 정리 화면과 라인번호가 있는 원문을
오갑니다. 코드는 줄바꿈하지 않으므로 긴 줄은 `Left`/`Right` 로 봅니다. 검색은
화면에 보이는 글자에서 찾으므로 마크다운 기호나 줄이 나뉜 구절은 원문에서 찾습니다.
2MB 를 넘거나 정리하면 지나치게 길어지는 파일은 원문으로만 엽니다. 서버 파일도 똑같이 동작합니다.

| 정리 화면 | 원문 (`F2`) |
| --- | --- |
| ![정리한 마크다운](docs/markdown-formatted.png) | ![마크다운 원문](docs/markdown-source.png) |

#### JSON 뷰어

JSON 파일(`.json`, `.jsonc`, `.geojson`, `.webmanifest`, `.ipynb`, 줄마다 값이 하나인
`.jsonl`/`.ndjson`)은 트리로 엽니다. `Up`/`Down` 으로 이동하고, `Right` 는 객체나 배열을
열고(이미 열려 있으면 첫 항목으로), `Left` 는 닫거나 상위 항목으로 갑니다. `Enter`,
`Space`, 클릭으로도 열고 닫으며, `+` 는 모두 열기, `-` 는 모두 닫기입니다. 긴 값에서는
`Left`/`Right`, 어디서나 `Shift+Left`/`Shift+Right` 로 옆을 봅니다. `F2` 로 일반 텍스트와
트리를 오가며, 보던 자리와 열어 둔 상태가 남습니다. 검색은 닫힌 항목 속까지 찾아 열어
줍니다. 키 순서, 중복 키, 숫자 표기는 원문 그대로이고, 주석과 끝 쉼표도 받아 줍니다.
올바른 JSON 이 아니거나 항목이 백만 개를 넘으면 아래에 이유를 적고 텍스트로 엽니다.

| 트리 | 일반 텍스트 (`F2`) |
| --- | --- |
| ![JSON 트리](docs/json-tree.png) | ![JSON 텍스트](docs/json-text.png) |

#### 코드 색 구분

**42개 언어**에 색을 입힙니다.

| 분류 | 언어 |
| --- | --- |
| 시스템 | C, C++, Objective-C, Rust, Go, Zig, Swift |
| JVM / .NET | Java (Groovy, Gradle), Kotlin, Scala, C# |
| 스크립트 | Python, Ruby, PHP, Perl, Lua, R, Julia, Elixir |
| 웹 | JavaScript (JSX), TypeScript (TSX), HTML (Vue, Svelte), CSS, SCSS (Less, Sass) |
| 게임·앱·함수형 | GDScript (Godot), Dart, Haskell |
| 셸 | sh/bash/zsh, fish, PowerShell, Batch (.bat, .cmd) |
| 데이터·설정 | JSON, YAML, TOML, INI (.conf, .env, .properties), XML (SVG, plist), SQL, Protocol Buffers |
| 빌드·인프라 | Makefile, CMake, Dockerfile, Terraform (HCL) |

| 구분 | 색 |
| --- | --- |
| 키워드 | 자홍색, 굵게 |
| 함수 | 노란색 |
| 타입, 키, 속성 이름 | 밝은 하늘색 |
| 문자열 | 초록색 |
| 주석 | 회색, 기울임 |
| 숫자와 상수 | 밝은 빨간색 |
| 데코레이터, 매크로, 전처리기 | 어두운 노란색 |
| 변수(`$x`, 노드 경로) | 밝은 파란색 |

파일 비교(`Alt-P`)에서도 같은 색을 입힙니다. 마크다운도 칠하되 줄은 원문 그대로 보여 줍니다.
바탕색이 있는 줄에서는 글자가 잘 보이게 옅은 색을 씁니다.

언어는 파일 이름으로, 확장자가 없으면 `#!` 줄로 알아봅니다. 글자만 보고 칠하므로 드문
문법은 색이 틀릴 수 있습니다. 20,000바이트를 넘는 줄은 색 없이 보여 줍니다. 실제 색감은
터미널의 색 설정에 따라 다릅니다.

| Rust | Python |
| --- | --- |
| ![Rust 색 구분](docs/code-rust.png) | ![Python 색 구분](docs/code-python.png) |
| **TypeScript** | **HTML + CSS + JavaScript** |
| ![TypeScript 색 구분](docs/code-typescript.png) | ![HTML + CSS + JavaScript 색 구분](docs/code-html.png) |
| **GDScript (Godot)** | **C++** |
| ![GDScript (Godot) 색 구분](docs/code-gdscript.png) | ![C++ 색 구분](docs/code-cpp.png) |

### 비교(Compare) — Alt-P

`Alt-P`(macOS `Ctrl-P`)로 폴더 두 개나 파일 두 개를 나란히 비교합니다. 폴더나 파일에
커서를 두고 `Alt-P` 를 누른 뒤 비교할 상대를 고릅니다.

- **폴더**: 두 트리를 같은 줄에 맞춰 보여 줍니다. `≠` 는 다른 항목, 빨간색은 더 새로운 쪽,
  파란색(`+` / `-`)은 한쪽에만 있는 항목입니다. 가운데가 `=` 이면 서로 같습니다.
  `Enter` 나 `Right` 로 폴더를 펼칩니다.
- **로컬 폴더끼리**는 파일 **내용**을 비교합니다. 줄 끝의 CR 만 다른 텍스트 파일은 같은 것으로
  봅니다. 비교하는 동안 진행 창이 뜨고 `Esc` 로 취소합니다.
- **복사**: `Right` / `Left` 나 가운데 `→` / `←` 화살표 클릭으로, 확인을 거쳐 반대쪽에
  복사합니다. `Alt+Right` / `Alt+Left` 는 폴더를 통째로 복사합니다.
- **여러 파일·폴더**: `Space` 로 표시하고 `Ctrl-C`(또는 `Right` / `Left`)를 누릅니다. `Ctrl-C` 는
  포커스가 있는 쪽에서 반대쪽으로 복사하며, `Tab` 으로 쪽을 바꿉니다. 표시가 없으면 커서
  항목을 복사합니다.
- **복사하는 동안** 비교 창은 그대로 열려 있고, 몇 번째 파일인지(`File 2 of 5`), 그 파일이
  몇 % 됐는지, 전체는 몇 % 인지 보여 줍니다. `Esc` 로 취소합니다. 끝나면 그 자리에서 목록을
  새로 고칩니다.
- **파일**: 파일에서 `Enter` 를 누르면 줄 단위로 비교합니다. `F3` / `F4` 로 다른 곳을 오가고,
  `Right` / `Left` 로 현재 줄을 복사하며, `Esc` 를 누르면 저장할지 묻습니다.

폴더 비교:

![폴더 비교](docs/compare-folder.png)

파일 하나를 반대쪽으로 복사:

![폴더 비교의 복사 확인](docs/compare-copy.png)

파일 비교:

![파일 비교](docs/compare-file.png)

서버와도 같은 화면으로 비교합니다. 서버 비교와 자세한 동작은 [서버](#서버sftp--alt-n) 절에
있습니다.

### 서버(SFTP) — Alt-N

SFTP 로 서버에 접속해 로컬 파일과 나란히 놓고 씁니다. 탐색, 보기, 편집, 복사, 이동, 이름
변경, 삭제, 비교를 할 수 있습니다. 간단히는 이렇습니다.

1. **Settings > Network**(`Shift-F1`)에서 서버를 한 번 등록합니다.
2. `Alt-N`(macOS `Ctrl-L`)을 누르고 서버를 고릅니다.
3. 서버의 파일이 별도 창에 열립니다. `Tab` 으로 창을 오가고, `Ctrl-C` 는 반대쪽 창으로
   복사, `Ctrl-M` 은 이동입니다.

![서버 목록](docs/network-servers.png)

![로컬 목록 옆의 네트워크 창](docs/network-window.png)

**서버와 비교하기**: 로컬 파일이나 폴더를 고르고 `Alt-P` 를 누른 뒤, 서버 창에서 상대를 골라
`Enter` 를 누릅니다. 폴더면 먼저 옵션 창이 열립니다(`Space` 로 켜고 끄고 `Enter` 로 시작).

| 옵션 | 처음 값 | 뜻 |
|---|---|---|
| Skip log folders: log, logs | 켜짐 | 이름이 `log`, `logs` 인 폴더를 읽지 않고 통째로 뺌 |
| Skip temp folders: tmp, temp | 켜짐 | 이름이 `tmp`, `temp` 인 폴더도 같은 방식으로 뺌 |
| Skip `*.log` files | 켜짐 | |
| Skip `*.txt` files | 켜짐 | |
| Skip Node folders | 켜짐 | `node_modules`, `.next`, `.nuxt`, `.svelte-kit`, `.turbo`, `.parcel-cache` |
| Skip Rust folders | 켜짐 | `target` |
| Skip Python folders | 켜짐 | `__pycache__`, `.venv`, `venv`, `site-packages`, `.tox`, `.nox`, `.pytest_cache`, `.mypy_cache`, `.ruff_cache` |
| Skip Node/Python output folders | 꺼짐 | `dist`, `build` |
| Skip Java/Kotlin folders | 꺼짐 | `build`, `target`, `out`, `.gradle` |
| Skip C/C++ folders | 꺼짐 | `build`, `cmake-build-debug`, `cmake-build-release`, `CMakeFiles` |
| Skip C# folders | 꺼짐 | `bin`, `obj` |
| Skip Dart/Flutter folders | 꺼짐 | `build`, `.dart_tool` |
| Skip Godot folders | 꺼짐 | `.godot`, `.import` |
| Compare file contents | 꺼짐 | 끄면 크기와 수정 시각만 비교. 켜면 로컬 폴더끼리처럼 내용을 비교 |

빌드 폴더는 언어마다 빌드하거나 실행하거나 패키지를 설치할 때 생기는 폴더입니다. 이름만 보고 빼므로
빌드와 관계없는 `target` 폴더도 빠집니다. 비교하려면 그 줄을 끄세요. `dist`, `build`, `bin` 처럼 직접
만든 폴더일 수 있는 이름은 처음에 꺼져 있습니다. 두 줄에 함께 있는 이름은 하나만 켜져 있어도 빠집니다.

대소문자는 가리지 않습니다(`LOG`, `a.TXT`). 직접 표시한 항목은 빼지 않고, 표시한 폴더의 안쪽에만
적용합니다. 뺀 파일은 비교 창에서 폴더를 복사할 때도 빠지며, 창 맨 아래 줄에 무엇을 뺐는지 보여
줍니다.

**내용 비교와 인덱스**: 내용을 비교하려면 서버 파일을 내려받아야 해서 처음에는 오래 걸릴 수
있습니다. 파일마다 구한 해시(SHA-256)를 이 컴퓨터의 설정 폴더 안 숨김 폴더
`.compare/<사용자@서버_포트>/<폴더>/` 에 적어 둡니다. 서버나 비교한 폴더에는 아무것도 만들지 않습니다.
다음부터는 크기와 수정 시각이 그대로인 파일은 다시 내려받지 않습니다. 그래서 둘 다 그대로 둔 채
내용만 바꾼 서버 파일은 알아채지 못합니다. 모두 다시 읽게 하려면 `.compare` 폴더를 지우면 됩니다.

**선택한 항목만 비교하기**: 로컬 목록이나 서버 창, 또는 양쪽에서 `Space` 로 파일·폴더를 표시하고
`Alt-P` 를 누릅니다. 짝을 고르는 단계 없이, 표시한 항목을 모두 한 목록에 담아 지금 열려 있는 두
폴더에서 같은 이름끼리 비교합니다. 예를 들어 로컬에서 `A` 폴더, 서버에서 `B` 파일을 표시했으면
`A` 와 `B` 만 목록에 나옵니다.

![비교할 서버 폴더 고르기](docs/network-pick.png)

폴더 비교 — 왼쪽이 로컬, 오른쪽이 서버입니다. `Right` 는 올리기, `Left` 는 내려받기, `c` 는
**내용**을 비교해 그 자리에서 `=` 나 `≠` 로 표시합니다(복사하지 않습니다). `Space` 로 표시한
파일·폴더를 비교하고(같아 보이는 것도), 표시가 없으면 같지 않은 파일만 모두 비교합니다.

![로컬 폴더와 서버 폴더 비교](docs/network-compare-folder.png)

서버에 있는 파일과의 비교 — 오른쪽을 고치고 저장하면 서버에 올라갑니다.

![로컬 파일과 서버 파일 비교](docs/network-compare-file.png)

자세한 동작:

- `F12` > **Tools** > **Network servers** (또는 `Alt-N`, macOS `Ctrl-L`) 가 **네트워크 창**을
  엽니다 — 키와 같은 동작입니다. 서버 등록은 **Settings > Network** (`Shift-F1` → Network,
  또는 `F12` > Tools > Settings)에서 합니다. 맨 위에
  `[ + Add server ]` 버튼이 있고 그 아래에 등록된 서버 목록이 있습니다. 항목을 `Enter`
  (또는 클릭)하면 서버 편집 창이 열립니다. 필드는 인증 방식에 따라 달라집니다 — Name,
  Host, Port, User, Auth(`agent` / `key` / `password`), Remote dir 는 항상, `agent`·`key`
  는 **Key file** 칸이 보이고, `password` 는 Key file 칸이 사라지고 대신 Password +
  Save password 가 보입니다. Key file 칸에서 `Enter` 를 누르면 `~/.ssh` 에서 찾은 개인키
  (첫 줄이 `BEGIN … PRIVATE KEY` 헤더인 파일만 — 인증서·공개키는 제외) 목록과
  `(auto)`(비워 두면 `id_ed25519` → `id_ecdsa` → `id_rsa` 순서로 시도),
  `(type a path…)`(다른 경로 직접 입력)이 뜹니다. `.pem` 개인키(예: AWS Lightsail
  `LightsailDefaultKey-*.pem`)도 사용할 수 있으니 Key file 칸에 전체 경로를 입력하세요
  (RSA·ECDSA PEM 키 지원). 설정에 이미 있는 경로(`~` 축약·`~/.ssh`
  밖의 경로 포함)는 목록에 유지하고 선택해 두므로 그냥 `Enter` 를 눌러도 기존 경로가
  지워지지 않습니다. 편집 창 아래에는 고른 인증 방식의 간단한 설명이 나옵니다. `s` 는
  실제로 한 번 접속해 호스트키 지문을 기록하고 **연결이 성공했을 때만** 저장한 뒤
  **Settings > Network 서버 목록으로 돌아오며**(Esc 도 같은 화면으로), `t` 는 저장 없이
  테스트만 합니다. 목록에서 `n` 추가, `e` 편집, `d` 삭제, `t` 테스트, `i` 는
  `~/.ssh/config` 의 Host 별칭을 가져옵니다.
- 파일 목록에서 **`Alt-N`** (macOS 는 **`Ctrl-L`**) 을 누르면 **네트워크 창**이 열립니다 — 화면이 넓으면(120칸
  이상) **오른쪽**, 좁으면 **하단**에 붙는 패널이라 로컬 목록을 그대로 보면서 쓸 수
  있습니다. 먼저 서버를 고르고(비밀번호 인증이면 id/pwd 입력 — 볼트에 비밀번호가 있으면
  생략) 연결되면 창이 뜹니다. **이 컴퓨터 자신**(`localhost`, 루프백 주소, 이 컴퓨터의
  이름·주소)으로 지정한 서버는 `Same machine — … (already in the local list, not
  connected)` 안내와 함께 **연결하지 않습니다** — 두 창이 같은 파일을 보여 주게 되기
  때문입니다. `Tab` 으로 로컬 목록과 네트워크 창 사이에서 키 포커스를
  오갑니다(`Alt-N` 도 창으로 포커스를 준다). 포커스가 있는 창의 커서는 붉은색 바, 없는 창의 커서는
  검정에 가까운 어두운 바로 보입니다. 창은 로컬 목록과 **같은 모양의 원격 파일
  목록**입니다(이름·크기·시각, 열 수도 같은 2~4열 — `Ctrl-Left`/`Ctrl-Right` 로 두 창이
  함께 바뀝니다). **로컬 목록과 같은 키**를 원격 폴더에 대해 씁니다: 폴더에서 `Enter`
  로 들어가고(파일에서는 보기), `Backspace` 또는 `..` 행으로 올라가면 방금 나온 폴더에
  커서가 머무릅니다(로컬·원격 목록 모두), `Left`/`Right` 는
  열 이동, `Home`/`End`/`PgUp`/`PgDn` 이동, `.` 숨김(두 목록에 함께 적용), `Space` 표시, `Ctrl-A` 전체
  표시/해제, 글자 키는 그 글자로 시작하는 다음 항목으로 이동, `/` 경로 직접 입력, `F2`/`Ctrl-V` 선택한 파일 보기, `F1`~`F9`(Shift·Ctrl 조합도)
  는 설정된 hotkey 실행 — 서버 창에서 `%f`/`%F` 를 쓰는 hotkey(예: `nano %F`)는 원격 파일을
  임시로 받아 명령을 돌리고 내용이 바뀌면 서버로 되올립니다 — `Shift-D` 서버 드라이브/볼륨
  목록, `Shift-F` 서버 폴더 트리 고르기, `Ctrl-R` 이름 변경, `Ctrl-N`/`Ctrl-K` 폴더 생성,
  `Ctrl-D`/`Del` 삭제(`Confirm delete` 팝업 — 다른 확인창과 같은 박스에서 `Enter`/`y` 예,
  `Esc`/`n` 아니오 — 표시한 항목이 있으면 그것들을 차례로 지우고,
  없을 때만 커서 항목; 큐가 끝날 때까지 **양쪽 창 입력이 모두 잠겨**(키보드·마우스 클릭·
  Ctrl-X 종료까지) 로컬 입력창이 열리지 않고 창 사이 복사·이동도 시작할 수 없으며, 실패한
  항목이 있으면 목록을 다시 읽은 뒤 `Delete failed` 창에 경로와 이유를 모두 보여 줌 — 열려
  있던 창을 덮지 않고 위에 띄우며 Esc·오른쪽 클릭으로 닫으면 원래 창으로 돌아옴),
  `Ctrl-T` 빈 파일 생성, `Ctrl-S` 정렬 순환
  (이름 > 확장자 > 크기 > 시각), `Shift-N`/`E`/`S`/`T`/`-` 정렬 바꾸기 — 어느 창에서 바꾸든 로컬과
  서버 목록에 같은 정렬이 함께 적용됩니다 —, `Ctrl-O`/`F10`/`F11`/`F12` 메뉴·NCD·QCD(로컬),
  `Ctrl-Q` QCD, `Ctrl-X` 종료, `Esc` 창 닫기(연결 해제)입니다. 홈 폴더는 이름 변경·삭제할
  수 없습니다. 서버에서 할 수 없는 명령 — 압축(`Ctrl-Z`), 풀기(`Ctrl-E`), 찾기(`Ctrl-F`) — 은
  창 상태줄에 `… — local list only (Tab to local)` 안내를 띄웁니다. 내장 뷰어(`F2`/`Ctrl-V`)는
  **그 창 영역 안에만** 열립니다 — 로컬 목록에서 열면 로컬(왼쪽) 창, 서버 목록에서 열면 서버
  창을 덮고 다른 창은 그대로 보입니다. `Tab` 으로 좌우 창을 오가며(각 창이 자기 뷰어를 유지)
  `Esc` 는 지금 포커스가 있는 창의 뷰어만 닫습니다.
- **`Ctrl-M`**(및 `Ctrl-W`)은 창 사이 **이동**입니다 — 방향과 규칙은 복사와 같고, 원본은
  올리기/내려받기가 확인된 파일만 지웁니다(건너뜀·실패·취소된 항목의 원본은 남음). 이동으로
  비게 된 폴더는 목적지에 그 폴더가 실제로 있을 때만 정리합니다(만들기 실패·취소로 옮기지
  못한 폴더는 남김). 원본이 목적지와 같은 실제 파일이면(같은 장비·마운트 별칭) 그 원본은
  지우지 않고 요약에 `source(s) kept` 로 알립니다.
- 파일을 가리키는 링크는 그 **파일의 내용**을 올리고 내려받습니다. 폴더를 가리키는 링크는 끝없이
  돌 수 있어 따라가지 않으며, 깨진 링크와 함께 결과 창에 적습니다. 같은 이름의 **폴더**가 있는
  자리에는 파일을 올리거나 받지 않고 `a folder with that name already exists` 로 알립니다.
- **복사는 `Ctrl-C`** 로 합니다: 네트워크 창이 없으면 평소대로 로컬 복사이고, 열려 있으면
  **포커스가 있는 쪽**의 선택(표시한 항목, 없으면 커서 항목)을 **반대쪽 창의 현재 폴더**로
  복사합니다 — 로컬 → 원격은 업로드, 원격 창에 포커스가 있을 때의 원격 → 로컬은
  다운로드입니다. 폴더 하나만 골랐으면 같은 이름의 폴더로 복사됩니다. 업로드·이동은
  시작 전에 Yes/No 확인창으로 올릴 항목 목록과 대상 원격 폴더를 보여 주며, `Enter`/`y`
  를 눌러야 시작합니다(`Esc`/`n` 은 취소). 서버에 같은 이름의 파일이 이미 있으면 확인창에
  미리 알리고, 업로드 중에도 덮어쓸지 먼저 묻습니다: 덮어쓰기 / 모두 덮어쓰기 / 건너뛰기 /
  모두 건너뛰기 / 취소. 고른 항목만
  수집하므로(고른 파일 하나를 옮길 때 옆의 다른 폴더는 훑지 않는다) 전송이 끝나면 원격
  목록을 자동으로 다시 읽어 새 파일·바뀐 크기가 바로 보입니다. 고른 파일 중
  읽을 수 없게 된 항목은 조용히 빠지지 않고 이름과 이유를 실패로 보고하며, 몇 개든 전부
  스크롤 가능한 창에 보여 줍니다.
- **`Alt-P`** (macOS 는 **`Ctrl-P`**, 하단 바에 `C-P Compare`) 는 비교입니다(하단 바에 `Alt-P Compare` 가 항상 보입니다). 네트워크 창이 열려
  있으면 선택한 파일·폴더를 **반대쪽에서 고른** 항목과 비교합니다: 포커스가 있는 창에서
  `Alt-P` 를 누르면 포커스가 반대쪽 창으로 가고(제목이 `Pick counterpart` 로 바뀜) 파일이면
  파일, 폴더면 폴더를 골라 `Enter` 를 누릅니다 — 종류가 다르면 안내를 띄우고 다시 고르게
  하며, `Esc` 로 취소합니다. 어느 쪽이든 `Space` 로 표시한 항목이 있으면 고르는 단계 없이 표시한
  항목만 바로 비교합니다. 네트워크 창이 닫혀 있으면 고른 로컬 항목을 다른 로컬 항목과
  비교하며, **두 경우 모두 NCD(폴더 고르기)가 먼저 열립니다** — 폴더면 비교할 폴더를 골라
  `Enter` 를 누르면(`Compare Folder`) 두 폴더를 바로 비교하고, 파일이면 `Compare <이름> —
  pick folder` 창에서 폴더로 들어가 `Enter` 로 열면 그 폴더의 파일 목록(`Compare <이름>
  with — <폴더>`)이 나오고 파일을 골라 `Enter` 를 누르면 비교합니다(원래 파일 자신은 목록에
  없음). 그 파일 목록 창은 **원본 파일이 실제로 있는 칸의 반대쪽에 세로로 크게** 뜹니다 —
  화면에서 원본 칸의 위치를 재서 정하므로 원본 파일 이름·크기를 가리지 않습니다. 화면이 좁으면
  남는 폭에 맞춰 창 폭을 줄입니다(60열이면 반대쪽 절반만 사용). 양쪽 모두 자리가 없을 때만
  가운데 팝업으로 물러납니다. 목록은 **이름(알파벳, 대소문자 무시) 순**으로 정렬하고 크기를
  함께 보여 주며, 첫 글자를 누르면 그 글자로 시작하는 파일로 점프하고(같은 글자를 또 누르면
  다음 파일; 방향키·Home/End·PageUp/Down·숨김 토글로 커서를 옮기면 연속 점프가 끊깁니다 —
  메인 목록과 같은 규칙), `.` 로 숨김 파일을 보이거나 숨길 수 있습니다(처음엔 메인 목록의 숨김
  설정을 따르므로 숨김 파일만 있는 폴더도 고를 수 있음). 파일 비교는 **좌우 분할 차이 화면**으로 열립니다(왼쪽 = 로컬, 오른쪽 = 비교 대상; 다른 줄은 빨간 배경, 지금
  묶음은 주황 배경, 한쪽에만 있는 줄은 빗금; **커서 막대**가 있어 `Up/Down` 으로 줄을 옮기고
  화면 밖으로 나갈 때만 스크롤됩니다(폴더 비교와 같은 규칙; 왼쪽 막대는 파랑, 오른쪽은 자주);
  **맨 아래 두 줄**에는 커서가 놓인 줄의 왼쪽 문자열(위)과 오른쪽 문자열(아래)을 창 전체 폭으로
  길게 보여 주며(같은 파랑/자주 색) 좌우 칸에서 잘린 긴 줄도 다 읽을 수 있습니다. 두 칸 사이에는
  **세로선으로 구분된 3칸 띠**(`│ → │ =·≠ │ ← │`)가 있습니다 — 왼쪽 칸은 오른쪽으로 복사 화살표,
  가운데는 `=`(같은 줄) 또는 `≠`(다른 줄; 불확정은 `?`), 오른쪽 칸은 왼쪽으로 복사 화살표이며,
  **화살표는 다른 줄에만** 뜹니다(같은 줄에는 없음). 화살표를 **마우스로 클릭해도** 그 줄이
  복사되고, 키보드도 그대로 동작합니다 — **`Right`(`→`)는 커서 줄을 오른쪽으로, `Left`(`←`)는
  왼쪽으로 복사**합니다(한쪽에만 있는 줄은 반대쪽에 끼워 넣고 차이를 바로 다시 계산하지만 파일에는
  아직 쓰지 않습니다). 고친 것이 있는 채로 `Esc` 를 누르면
  `Save changes to <파일>?` 로 묻습니다 — 예면 저장, 아니오면 그대로 둡니다. **양쪽을 모두
  고쳤으면 왼쪽 → 오른쪽 순서로 따로 묻습니다**(로컬 파일은 그 자리에 쓰고, 원격 파일은 올립니다).
  고친 것이 없으면 `Esc` 로 바로 닫히고(폴더 비교에서 열었으면 그 화면으로 돌아옵니다);
  `F3` 다음 차이, `F4` 이전 차이). 줄 끝의 CR 은 무시합니다 — 글이 같으면 CRLF 줄과 LF
  줄은 **같은 줄**입니다(CRLF 줄에는 `␍` 가 보이고, CR 만 다르면 아래 줄에 알려 줍니다). 줄을
  복사하면 받는 파일의 줄 끝을 따릅니다. 나머지는 바이트 그대로 견줍니다 — 마지막 개행이 없으면
  `∎`, 잘못된 UTF-8 바이트는 `\xNN` 으로 보여 주므로 `hello\n` 과 `hello`, 0x80 과 0x81 은
  차이로 드러납니다. 표시는 서로
  다른 바이트가 같은 글로 보이지 않게 이스케이프합니다 — 탭은 `\t`(공백 아님), `\` 는 `\\`
  (글자 `\x80` 은 `\\x80`, 바이트 0x80 은 `\x80`), 실제 `␍`·`∎` 글자는 `\u{240d}`·`\u{220e}`.
  NUL 이 있는 파일은 같음/다름만 알립니다. 차이가 너무 많아 계산 예산을 넘긴 구간은 같은
  줄을 변경으로 단정하지 않고 `?` 를 둔 회색(현재 묶음은 밝은 회색, 주황이 아님)으로 칠하며
  아래 **제 줄**에 노란 `⚠ comparison limited` 를 80열에서도 보이게 표시합니다 — 그 안의
  한쪽만 있는 줄도 확정(로컬만/원격만)이 아니라 불확실로 표시합니다. 폴더
  비교는 트리 전체를 **Beyond Compare 식 좌우 두 칸 창**에서 보여 줍니다 — 왼쪽 칸은 로컬
  항목(표시 · 이름 · 크기 · 수정 시각), 오른쪽 칸은 원격 항목을 같은 줄에 맞춰 놓습니다.
  색으로 무엇이 바뀌었는지 알려 줍니다: **수정 시각이 더 나중인(변경된) 쪽이 붉은색**
  (`L` 로컬이 새로움, `R` 원격이 새로움; 크기만 다르면 날짜를 견줘 늦은 쪽이 붉고, 날짜도
  같으면 양쪽 다 붉게 `≠`), **한쪽에만 새로 생긴 항목은 푸른색**(`+` 로컬만, `-` 원격만),
  파일↔폴더가 다른 항목은 자홍(`!`), 같은 항목은 회색입니다. 폴더는 **트리**입니다 — 처음엔 모두
  **접힌 채** `▸` 화살표로 시작하고, 폴더에서 `Enter`(또는 `Right`)로 펼치고(`▾`) 다시 `Enter`
  (또는 `Left`)로 접습니다; 접힌 줄에서 `Left` 는 부모 폴더로 올라갑니다. 숨김 항목(이름이 `.`
  으로 시작)은 **기본으로 감춤**이고 `.` 로 토글합니다. 폴더 줄은 빨간 계열입니다: 변경 없는
  폴더는 **어두운 빨강**, 안에 바뀐 항목이 있는 폴더는 **밝은 빨강**, 한쪽에만 새로 생긴 폴더는
  파일처럼 푸르게 칠합니다. 파일 줄에 커서를 두고 `Enter` 를 누르면 두 사본을 **파일 비교**(좌우
  차이 화면)로 열고, `Esc` 를 누르면 접기·펼침과 선택을 그대로 둔 채 폴더 비교로 돌아옵니다.
  돌아오면 본 결과가 그 줄에 반영됩니다 — 다른 곳이 없으면(날짜나 줄 끝 CR 만 다르면) `=`, 있으면
  `≠` 이고, 고쳐서 저장한 결과도 마찬가지입니다.
  두 칸 사이에는 **세로선으로 구분된 3칸 띠**(`│ → │ =·≠ │ ← │`)가 있습니다 — 왼쪽 칸은 오른쪽으로
  복사 화살표, 가운데는 `=`(같음) 또는 `≠`(다름), 오른쪽 칸은 왼쪽으로 복사 화살표입니다.
  **화살표는 실제로 다른 줄에만** 뜹니다 — 한쪽에만 있는 항목, 크기 다름, 종류(파일↔폴더) 다름,
  또는 그런 변경이 들어 있는 폴더. **수정 시각만 다른 파일**(`L`/`R`, 같은 크기)은 새로움 쪽이
  붉게 칠해질 뿐 다른 파일로 치지 않으므로 가운데는 `=` 이고 화살표가 없습니다. 같은 줄도
  **`Space` 로 표시(선택)** 하면 `*` 표시와 함께 화살표가 떠서 같은 파일도 복사할 수 있습니다. 화살표를 **마우스로 클릭해도** 복사되고 키보드도 그대로
  동작합니다 — 파일 줄에서 `Right`(`→`)는 그 파일을 오른쪽으로, `Left`(`←`)는 왼쪽으로 복사
  (`Alt+Right`/`Alt+Left` 는 폴더 줄과 그 아래 전체도 복사). 복사는 먼저 `Copy → <항목> to
  <대상>?` 확인(예/아니오)을 **폴더 비교 창 위에 뜨는 확인창**으로 묻고(비교창은 그대로 보임)
  그때 바로 합니다 — 로컬 폴더끼리는 바로 복사하고, 원격은 올리기/내려받기로 전송합니다.
  그동안 **비교 창은 닫히지 않습니다** — 진행 창이 그 위에 뜨고, 끝나면 접기·선택을 유지한 채
  그 자리에서 결과를 새로 고칩니다(이제 같아진 파일의 표시는 지웁니다). 좌우 중 한 쪽이 키보드 포커스를 가지며
  (처음은 왼쪽/로컬, **`Tab`** 으로 반대쪽으로 옮김), 포커스가 있는 쪽은 커서 막대를 **현재
  선택 색으로 밝게** 그리고 머리줄도 흰색, 포커스가 없는 쪽은 커서 막대를 **어두운 빨강**으로
  그리고 머리줄은 회색으로 그립니다.
  목록은 커서가 보이는 화면 안에서는 커서만 움직이고(스크롤하지 않음) 화면 밖으로 나갈 때만
  따라 내려가거나(맨 아래) 올라갑니다(맨 위). 두 폴더가 모두 로컬이면 머리줄에 `LOCAL`/`REMOTE`
  대신 두 폴더의 전체 경로를 보여 줍니다. `c` 는 양쪽에
  있는 파일의 내용을 비교해 목록을 그 자리에서 바꿉니다. `Space` 로 표시한 것(폴더면 그 안 전부)을
  비교하고, 표시가 없으면 같지 않은 파일만(항목을 골라서 연 비교면 전부) 비교합니다 — 내용이
  같으면(CR 만 달라도) `=` 가 되고, `Esc` 로 멈추면 목록은 그대로입니다. `a` 는 모든 로컬 파일을
  비교한 원격 폴더로 올립니다. 일부만 올리려면 `Space` 로 표시하고 `Ctrl-C` 를 누릅니다.
  `Esc` 로 닫습니다(비교가 도는 중 `Esc` 는 취소).
  읽지 못한 폴더는 조용히 빼지 않습니다 — 창 아래 노란 줄에 `읽지 못함 — w 로 상세` 와 첫
  경로를 보여 주고 **`w`** 를 누르면 모든 경로와 원인을 전체 목록으로 보여 줍니다(그릴
  때마다 창 폭에 맞춰 다시 접고, 스크롤 가능하며, 경로 안의 공백도 그대로 보존). 업로드
  요약에도 건수와 경로를 다시 적습니다.
- 업로드·다운로드 모두 `.{name}.ndir-part`(+ 원본 크기·시각을 적은 `.ndir-part.meta`)에 쓰고,
  크기까지 확인된 뒤에만 실제 이름으로 바꿉니다. 기존 파일을 먼저 지우지 않으므로 실패·취소해도
  원본은 그대로이고, 취소·끊김이 나면 part 파일이 남아 다음에 그 위치부터 이어받습니다 —
  단, 이어받기 전에 part 앞부분을 로컬 원본의 같은 구간과 비교해 다르면(다른 원본이거나
  내용이 바뀐 part) 버리고 처음부터 보냅니다. 덮어쓰기 충돌은 먼저 묻습니다: 덮어쓰기 /
  모두 덮어쓰기 / 건너뛰기 / 모두 건너뛰기 / 취소. 0바이트 파일도 전송하고, 백업 3단계
  교체에서 복원까지 실패하면 오류에 백업 경로(`.{name}.ndir-bak-<pid>`)를 남기고 백업을
  지우지 않습니다.
- 인증은 세 가지입니다. **agent** 는 ssh-agent 에 미리 올려 둔 키(`ssh-add ~/.ssh/id_ed25519`)
  로 인증합니다 — 에이전트가 서명하므로 비밀번호도 키 파일도 필요 없고, 에이전트에 받아 줄
  키가 없으면 Key file(지정한 것, 없으면 `~/.ssh` 기본 키 `id_ed25519`·`id_ecdsa`·`id_rsa`
  순)로 시도합니다. Linux/macOS 는 `SSH_AUTH_SOCK`, Windows 는 `\.\pipe\openssh-ssh-agent`
  또는 Pageant 를 씁니다. **key** 는 개인키 파일(기본 `~/.ssh/id_ed25519`·`id_ecdsa`·`id_rsa`
  순 — `.pem` 개인키 파일 경로도 사용 가능), **password** 는 사용자 비밀번호입니다.
  호스트키는 `~/.ssh/known_hosts` 와 서버에 저장된 지문으로 확인하며, 지문이 바뀌면
  연결을 거부합니다.
  처음 보는 호스트키는 **인증 전에** 멈춥니다 — 전용 확인 화면(서버 필드 대신 지문)에서
  `SHA256:` 지문 **전체**를 줄바꿈해 보여 주고 `y` 로 신뢰(저장·연결), `n` 으로 취소합니다.
  창이 너무 작아 지문 전체를 보여 줄 수 없으면 "resize" 안내만 그리고 `y` 를 거부합니다
  (읽지 못한 키를 신뢰할 수 없게). Alt-N 흐름의 Yes/No 확인 창도 같은 규칙을 씁니다 —
  지문 전체가 들어가지 않으면 Enter/`y` 를 무시합니다. 신뢰하지 않은 서버로 인증 정보를
  보내지 않습니다.
- `servers.json` 에는 호스트·포트·사용자·키 경로와 호스트키 지문만 저장합니다. 비밀번호는
  **Save password** 를 켠 경우에만 AES-256-GCM 으로 암호화해 `secrets.vault` 에 넣고, 키는
  32바이트 랜덤 `vault.key`(둘 다 0600, `config.json` 옆)입니다. 파일 유출은 막지만 같은
  계정은 막지 못합니다 — 키가 볼트 옆에 있습니다. 켜지 않으면 비밀번호는 그 세션의 메모리에만
  있습니다.

### 설정

`Shift+F1` 설정 창에서 표시 옵션, 색상 테마(24개 항목 × 16색), 기능키, 글꼴 안내,
정보를 볼 수 있습니다. `←`/`→` 로 메뉴와 설정 내용 사이의 포커스를 옮기고, `↑`/`↓`
는 포커스가 있는 쪽 안에서 이동합니다. `Enter` 는 메뉴 항목을 열거나 선택한 설정을
바꾸고, `Del` 은 핫키를 지웁니다. 테마·핫키·최근 대상·QCD 슬롯은 모두 한 파일에
저장됩니다.

```
~/.config/ndir/config.json      # 또는 $XDG_CONFIG_HOME/ndir/config.json
```

윈도우와 macOS 에서는 각 플랫폼의 설정 디렉토리를 사용합니다.

## 참고 및 한계

- 압축은 **zip 만** 내장 지원합니다. rar, 7z, lzh 등은 다루지 않습니다.
- 삭제는 시스템 휴지통을 사용합니다. `delete_to_trash` 를 `false` 로 두면 일반 삭제도
  영구 삭제가 됩니다.
- 키티 키보드 프로토콜을 지원하지 않는 터미널에서는 `Ctrl+M` 이 `Enter` 와 구분되지
  않습니다. 이때는 `Ctrl+W` 로 이동하십시오.
- macOS 에서는 `F11`/`F12` 가 시스템 볼륨 키라서 `Ctrl+Q` 가 QCD, `Ctrl+O` 가 메뉴를
  엽니다. 상·하단 바에 `C-Q` / `C-O` 로 표시됩니다.
- macOS 에서 `Alt` 는 `Option` 키입니다. 키보드 배열이 미국식이 아니면(한글 등) Ghostty 의
  `macos-option-as-alt` 기본값이 `false` 라서 `Option+N` 이 특수 문자로 입력되고
  `Alt-N`(네트워크 서버), `Alt-P`, `Alt-R`, `Alt-F`, `Alt-M` 이 터미널에서 오지 않습니다.
  Ghostty 설정에 `macos-option-as-alt = true` 를 넣고 다시 읽어 주십시오. 이 설정 없이도
  `Esc` → `Tools` → `Network servers` 로 메뉴에서 서버 목록을 열 수 있습니다.
- macOS 기본 Terminal.app 에서도 프로필마다 **Use Option as Meta Key**(설정 → 프로필 →
  키보드)가 꺼져 있으면 `Option` 이 `Alt` 로 오지 않아 `Option+N` 이 특수 문자로 입력되고
  `Alt-N`/`Alt-P`/`Alt-R`/`Alt-F`/`Alt-M` 이 동작하지 않습니다. 이 항목을 켜고 Terminal 을 다시
  실행하면 됩니다.
- Ghostty 처럼 modifier 단독 입력을 전달하지 않는 터미널에서는 상단 바가 바뀌지 않습니다.
  조합키로 추측해 바꾸던 동작은 오히려 혼동을 주어 없앴습니다.
- 키티 키보드 프로토콜의 "모든 키 보고"(플래그 8) 모드에서는 Shift+8 이 `8`+Shift 처럼
  **shift 없는 글자 + Shift** 로 옵니다. Ndir 은 **글자 입력 칸(찾기·필터·명령·이름 변경)이
  열려 있을 때만** US 배열의 기호를 되살리고(`8`→`*`, `/`→`?`, `;`→`:` …) 그 모드도 끄므로
  Ghostty 에서도 찾기 창의 Name 칸에 `*.log` 를 입력할 수 있습니다. 목록 탐색 중에는
  아무것도 바꾸지 않으며, 변환은 US 배열을 가정합니다. 목록에서는 `Shift+/` 를 필터 키로
  직접 처리합니다(그냥 `/` 는 명령 입력창).
- SFTP 전송은 파일 하나씩, 쓰기 요청을 파이프라인(최대 16개, 32 KiB 패킷)으로 보냅니다.
  여러 파일을 동시에 보내는 병렬 전송은 아직 없지만 큰 파일 하나는 링크를 채웁니다.
- SFTP 다운로드(서버 → 로컬)는 아직 없습니다. 업로드·원격 관리·compare 만 있고 다운로드는
  같은 엔진으로 후속 예정입니다.
- 실행 검증은 리눅스(Wayland, Ghostty)에서 했습니다. 윈도우와 macOS 는 `cargo check`
  로만 확인했으므로 실제 세션에서의 동작은 아직 검증되지 않았습니다.
- 한글 글리프 폭이 라틴 글자 폭의 정확히 2배인 고정폭 글꼴(D2Coding 등)을 쓰면 칸이
  어긋나지 않습니다. 폭이 1.84배 정도인 폰트는 한글만 간격이 어색해 보일 수 있습니다.

## 만든 사람

**Kyle Byun** — <byunhy69@gmail.com>

- 홈페이지: <https://geeknnerd.com/>
- GitHub: <https://github.com/KyleByun/Ndir>

Ndir 안의 `About` 에도 같은 정보가 나오고, 색으로 표시된 줄을 클릭하면 열립니다(창은 그대로
열려 있습니다).

## 라이선스

MIT.

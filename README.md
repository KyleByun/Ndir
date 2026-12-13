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

- Hotkey bar, Path bar, file list, status bar and action bar — the classic Mdir layout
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
- Live filter (`?`), path/mask filter (`Ctrl+F`), shell command with output popup (`/`)
- File sizes in 1000-based units (`999`, `1.0K`, `2.5M`, `1.5G`)

**Navigation**

- `F10` **NCD** — a directory tree with box-drawing guides, expand/collapse, rename,
  mkdir and delete from inside the tree. With two or more drives the drive list sits
  at the top of the tree, so you pick a drive first and walk down from there
- `Shift+F` **Select folder** — opens the same tree in pick mode; `Enter` moves to the
  chosen folder
- `Tab` **Folder toggle** — the first `Tab` opens the tree so you pick the partner
  folder, afterwards every `Tab` jumps back and forth between the two folders
- `F11` **QCD** — ten quick-access directory slots
- `F12` **Menu** — the same operations as a menu, with check marks showing current state

![NCD directory tree](docs/screenshot-2.png)

**Keys**

- Function keys `F1`–`F9`, `Shift+F2`–`F9`, `Ctrl+F1`–`F9` run commands you register;
  pressing an empty slot opens a prompt to type one
- Command variables: `%F` selected file, `%D` current directory (shell-quoted),
  `%f` / `%d` the same without quoting
- The top bar switches to the `Shift` or `Ctrl` set while a modifier is held, with a
  fallback for terminals that do not report bare modifier keys
- Kitty keyboard protocol is used when available and released while an external program
  (editor, pager) runs

![Copy destination picker](docs/screenshot-3.png)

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
| `Enter` | open directory, run program, view archive or text (documents open in the OS viewer) |
| `Space` | mark / unmark the file |
| `.` / `\` | parent directory / root |
| `[` / `]` | previous / next drive |
| `Shift+D` | drives / volumes picker (Enter jumps to it) |
| letter key | jump to the next file starting with that letter |
| `Ctrl+Right` / `Ctrl+Left` | more / fewer columns (2–4) |
| `Ctrl+S` | cycle sort: Name → Ext → Size → Date |
| `Shift+N` / `E` / `S` / `T` | sort by name / ext / size / date |
| `Shift+Z` / `Shift+A` | show hidden files / show hidden + attributes |
| `Shift+G` / `Shift+L` | executables only / lowercase names |
| `Shift+-` | reverse the sort order |
| `Shift+R` | refresh this folder (also `Ctrl+Shift+R`) |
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
| `Ctrl+D` / `Del` | move to trash |
| `Shift+Del` | delete permanently, no confirmation |
| `Ctrl+V` | view |
| `F2` | view (fixed — cannot be reassigned) |
| `Ctrl+F` | find files below this folder |
| `Alt+F` | find history — last 10 finds, `Enter` runs one again |
| `Ctrl+Backspace` | previous directory |
| `Ctrl+X` | quit |

### Windows and dialogs

| Key | Action |
| --- | --- |
| `Shift+F1` | settings (fixed, cannot be reassigned) |
| `Shift+F` | select folder (NCD pick mode) |
| `Tab` | jump between the current folder and the picked one |
| `F10` | NCD directory tree |
| `F11` | QCD quick directory slots |
| `F12` | menu |
| `F1` | help |

Inside NCD: `Up`/`Down` move, `Left` collapse or go to parent, `Right` expand,
`Enter` jump, `F2` rescan, `F3` change drive, `F6` rename, `F7` mkdir, `F8` delete
(`Shift+F8` permanent), `F9` directory size. When the machine has two or more drives
each drive is a top-level row (`Home` jumps to them); in pick mode (`Shift+F`, `Tab`)
`Enter` moves to the selected folder and `Esc` cancels.

Inside the archive viewer: `Space` marks an entry, `a` marks all, and `e` extracts the
marked entries (or everything when nothing is marked). Extraction asks for the target
folder first — `Enter` extracts, `Esc` returns to the archive listing.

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
  `Ctrl+Shift+F` is accepted too when the terminal reports the Shift bit.

### Viewer

`F2` (fixed) or `Ctrl+V` opens the built-in viewer; `Enter` opens text files in it as
well.

- Text files are shown line by line with a line-number bar on the left (dark gray
  background, white numbers aligned right).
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
- Some terminals (Ghostty, for instance) never deliver a bare `Shift`/`Ctrl` press, so the
  bar switches on key combinations instead of on the modifier alone.
- Tested on Linux (Wayland, Ghostty). Windows and macOS are cross-checked by
  `cargo check` only — the code paths exist but are unverified in a real session.
- A terminal font whose Hangul glyphs are exactly twice as wide as the Latin ones
  (D2Coding, for example) keeps columns aligned; see `docs/` notes in the commit log.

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

- 기능키 바, Path 바, 파일 목록, 상태줄, 액션 바로 이어지는 Mdir식 레이아웃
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
- 실시간 필터(`?`), 경로/파일스펙(`Ctrl+F`), 셸 명령과 결과 팝업(`/`)
- 파일 크기는 1000 단위로 `999`, `1.0K`, `2.5M`, `1.5G` 처럼 표시

**이동**

- `F10` **NCD** — `├─ └─ │` 연결선이 있는 디렉토리 트리. 펼치기/접기, 이름 변경,
  생성, 삭제까지 트리 안에서 처리. 드라이브가 2개 이상이면 트리 최상단에 드라이브
  목록이 나와, 드라이브를 먼저 고르고 그 아래로 내려가며 폴더를 고릅니다
- `Shift+F` **폴더 선택** — 같은 트리를 선택 모드로 열어 `Enter` 로 그 폴더로 이동
- `Tab` **폴더 토글** — 처음 누르면 트리가 열려 짝이 될 폴더를 고르고, 그 다음부터는
  `Tab` 한 번에 두 폴더 사이를 오갑니다
- `F11` **QCD** — 자주 쓰는 디렉토리 10개를 지정해 두고 바로 이동
- `F12` **메뉴** — 같은 기능을 메뉴로. 현재 상태가 `[x]` 로 표시됩니다

![NCD 디렉토리 트리](docs/screenshot-2.png)

**키**

- `F1`~`F9`, `Shift+F2`~`F9`, `Ctrl+F1`~`F9` 에 명령을 등록해 실행합니다.
  비어 있는 자리를 누르면 바로 입력창이 열려 등록할 수 있습니다
- 명령 안에서 `%F`(선택한 파일), `%D`(현재 디렉토리)는 셸 인용까지 붙여 치환되고,
  `%f` / `%d` 는 인용 없이 치환됩니다
- `Shift` 나 `Ctrl` 을 누르고 있는 동안 상단 바가 그 조합의 등록 목록으로 바뀝니다
  (단독 modifier 를 보내지 않는 터미널에서는 조합키로 동작)
- 외부 편집기를 실행하는 동안에는 키티 키보드 프로토콜을 잠시 해제해, nano 같은
  프로그램에서 `Ctrl+X` 가 깨지지 않습니다

![복사 대상 선택](docs/screenshot-3.png)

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
| `Enter` | 디렉토리 열기, 프로그램 실행, 압축·텍스트 보기 |
| `Space` | 파일 선택(마킹) |
| `.` / `\` | 상위 디렉토리 / 루트 |
| `[` / `]` | 이전 / 다음 드라이브 |
| `Shift+D` | 드라이브(볼륨) 선택 창 — Enter 로 이동 |
| 문자키 | 그 글자로 시작하는 다음 파일로 이동 |
| `Ctrl+→` / `Ctrl+←` | 칸 수 늘리기 / 줄이기 (2~4) |
| `Ctrl+S` | 정렬 순환: 이름 → 확장자 → 크기 → 날짜 |
| `Shift+N` / `E` / `S` / `T` | 이름 / 확장자 / 크기 / 날짜로 정렬 |
| `Shift+Z` / `Shift+A` | 숨김 파일 표시 / 숨김 + 속성 표시 |
| `Shift+G` / `Shift+L` | 실행 파일만 / 소문자 표시 |
| `Shift+-` | 정렬 순서 뒤집기 |
| `Shift+R` | 현재 폴더 다시 읽기 (`Ctrl+Shift+R` 도 동작) |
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
| `Ctrl+D` / `Del` | 휴지통으로 이동 |
| `Shift+Del` | 확인 없이 즉시 영구 삭제 |
| `Ctrl+V` | 보기 |
| `F2` | 보기 (고정 — 다른 키로 바꿀 수 없음) |
| `Ctrl+F` | 이 폴더 아래에서 파일 찾기 |
| `Alt+F` | 찾기 기록 — 최근 10건, `Enter` 로 다시 실행 |
| `Ctrl+Backspace` | 이전 디렉토리 |
| `Ctrl+X` | 종료 |

### 창과 대화상자

| 키 | 동작 |
| --- | --- |
| `Shift+F1` | 설정 (고정, 다른 키로 바꿀 수 없음) |
| `Shift+F` | 폴더 선택 (NCD 선택 모드) |
| `Tab` | 현재 폴더와 선택해 둔 폴더를 오가기 |
| `F10` | NCD 디렉토리 트리 |
| `F11` | QCD 빠른 디렉토리 |
| `F12` | 메뉴 |
| `F1` | 도움말 |

NCD 안에서는 `↑`/`↓` 이동, `←` 접기·부모로, `→` 펼치기, `Enter` 이동,
`F2` 다시 읽기, `F3` 드라이브 전환, `F6` 이름 변경, `F7` 생성, `F8` 삭제
(`Shift+F8` 은 영구 삭제), `F9` 디렉토리 크기. 드라이브가 2개 이상이면 드라이브마다
최상단 항목이 생기고(`Home` 으로 바로 위로), 선택 모드(`Shift+F`, `Tab`)에서는
`Enter` 가 그 폴더로 이동, `Esc` 가 취소입니다.

압축 보기 안에서는 `Space` 로 항목을 지정하고 `a` 로 전체 지정, `e` 로 지정한 항목만
(지정이 없으면 전체) 풉니다. 풀기 전에 대상 폴더를 묻고, `Enter` 면 풀고 `Esc` 면
압축 내용 화면으로 돌아옵니다.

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
  터미널에서는 `Ctrl+Shift+F` 도 함께 동작합니다.

### 뷰어

`F2`(고정) 또는 `Ctrl+V` 로 내장 뷰어를 엽니다. `Enter` 도 텍스트 파일은 뷰어로
엽니다.

- 텍스트 파일은 줄마다 왼쪽 라인번호 바와 함께 보여 줍니다(진한 회색 바탕, 흰 숫자를
  오른쪽 정렬).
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
- Ghostty 처럼 modifier 단독 입력을 전달하지 않는 터미널에서는 상단 바가 조합키를 눌렀을
  때 바뀝니다.
- 실행 검증은 리눅스(Wayland, Ghostty)에서 했습니다. 윈도우와 macOS 는 `cargo check`
  로만 확인했으므로 실제 세션에서의 동작은 아직 검증되지 않았습니다.
- 한글 글리프 폭이 라틴 글자 폭의 정확히 2배인 고정폭 글꼴(D2Coding 등)을 쓰면 칸이
  어긋나지 않습니다. 폭이 1.84배 정도인 폰트는 한글만 간격이 어색해 보일 수 있습니다.

## 라이선스

MIT.

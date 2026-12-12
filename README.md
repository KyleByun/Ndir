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
| `bin/keytest-linux-x86_64` | Linux x86-64 | keyboard diagnostics tool |
| `bin/keytest-windows-x86_64.exe` | Windows x86-64 | keyboard diagnostics tool |

### `ndir --install`

One command puts the binary on your `PATH` so that `ndir` works from any directory.
It copies the running binary, copies `keytest` when it sits next to it, and tells you
whether the target folder is already on `PATH`.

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
  mkdir and delete from inside the tree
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
| `Enter` | open directory, run program, view archive or text |
| `Space` | mark / unmark the file |
| `.` / `\` | parent directory / root |
| `[` / `]` | previous / next drive |
| letter key | jump to the next file starting with that letter |
| `Ctrl+Right` / `Ctrl+Left` | more / fewer columns (2–4) |
| `Ctrl+S` | cycle sort: Name → Ext → Size → Date |
| `Ctrl+N` / `E` / `T` / `O` | sort by name / ext / date / none |
| `Ctrl+Z` / `Ctrl+A` | show hidden files / show hidden + attributes |
| `Ctrl+G` / `Ctrl+L` / `Ctrl+U` | executables only / lowercase names / select all |
| `?` | live filter (type to narrow, `Esc` clears) |
| `/` | run a shell command, result in a popup |

### File operations

| Key | Action |
| --- | --- |
| `Ctrl+C` | copy to a chosen directory |
| `Ctrl+M` | move (`Ctrl+W` where the terminal cannot distinguish it) |
| `Ctrl+R` | rename |
| `Ctrl+D` / `Del` | move to trash |
| `Shift+Del` | delete permanently, no confirmation |
| `Ctrl+V` | view |
| `Ctrl+F` | path or wildcard mask |
| `Ctrl+Backspace` | previous directory |
| `Ctrl+X` | quit |

### Windows and dialogs

| Key | Action |
| --- | --- |
| `Shift+F1` | settings (fixed, cannot be reassigned) |
| `F10` | NCD directory tree |
| `F11` | QCD quick directory slots |
| `F12` | menu |
| `F1` | help |

Inside NCD: `Up`/`Down` move, `Left` collapse or go to parent, `Right` expand,
`Enter` jump, `F2` rescan, `F3` change drive, `F6` rename, `F7` mkdir, `F8` delete
(`Shift+F8` permanent), `F9` directory size.

Inside the archive viewer: `Space` marks an entry, `a` marks all, `x` extracts the
marked entries (or everything when nothing is marked).

### Settings

`Shift+F1` opens the settings dialog: display options, the color theme (24 slots,
16 colors each), hotkey slots, font guidance and the About box. Everything — theme,
hotkeys, recent targets, QCD slots — is stored in one file:

```
~/.config/ndir/config.json      # or $XDG_CONFIG_HOME/ndir/config.json
```

Windows and macOS use the platform config directory.

### Diagnostics

`keytest` (built alongside `ndir`) shows exactly what the terminal sends and which
keyboard protocol features it supports — handy when a key does not behave.

```sh
./target/release/keytest            # parsed key events
./target/release/keytest --raw      # raw bytes, hex and ASCII
./target/release/keytest --log k.log
```

The screenshots in this README are rendered from `--snapshot` output by
`tools/render_snapshot.py`, so they can be regenerated:

```sh
./target/release/ndir --snapshot 116x30:/tmp/s.json --dir ~/somewhere
python3 tools/render_snapshot.py /tmp/s.json shot.png
```

## Notes and limits

- Archives: **zip only**, built in. `rar`, `7z`, `lzh` and friends are not supported.
- Delete uses the system trash (`trash` crate). Set `delete_to_trash` to `false` to make
  plain delete permanent.
- `Ctrl+M` is indistinguishable from `Enter` in terminals that do not implement the kitty
  keyboard protocol; `Ctrl+W` always works for move.
- Some terminals (Ghostty, for instance) never deliver a bare `Shift`/`Ctrl` press, so the
  bar switches on key combinations instead. The badge at the right of the action bar shows
  the mode: `kitty`, `combo`, `legacy` or `bar:off`.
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
| `bin/keytest-linux-x86_64` | 리눅스 x86-64 | 키 입력 진단 도구 |
| `bin/keytest-windows-x86_64.exe` | 윈도우 x86-64 | 키 입력 진단 도구 |

### `ndir --install`

한 번 실행하면 바이너리를 `PATH` 에 넣어, 어느 디렉토리에서나 `ndir` 로 실행됩니다.
실행 중인 파일을 복사하고, 같은 폴더에 `keytest` 가 있으면 함께 복사합니다. 대상 폴더가
이미 `PATH` 에 들어 있는지도 알려 줍니다.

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
  생성, 삭제까지 트리 안에서 처리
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
| 문자키 | 그 글자로 시작하는 다음 파일로 이동 |
| `Ctrl+→` / `Ctrl+←` | 칸 수 늘리기 / 줄이기 (2~4) |
| `Ctrl+S` | 정렬 순환: 이름 → 확장자 → 크기 → 날짜 |
| `Ctrl+N` / `E` / `T` / `O` | 이름 / 확장자 / 날짜 / 정렬 안 함 |
| `Ctrl+Z` / `Ctrl+A` | 숨김 파일 표시 / 숨김 + 속성 표시 |
| `Ctrl+G` / `Ctrl+L` / `Ctrl+U` | 실행 파일만 / 소문자 표시 / 전체 선택 |
| `?` | 실시간 필터 (입력하는 대로 좁혀지고 `Esc` 로 해제) |
| `/` | 셸 명령 실행, 결과는 팝업으로 |

### 파일 작업

| 키 | 동작 |
| --- | --- |
| `Ctrl+C` | 복사 |
| `Ctrl+M` | 이동 (`Ctrl+W` 는 어느 터미널에서나 동작) |
| `Ctrl+R` | 이름 변경 |
| `Ctrl+D` / `Del` | 휴지통으로 이동 |
| `Shift+Del` | 확인 없이 즉시 영구 삭제 |
| `Ctrl+V` | 보기 |
| `Ctrl+F` | 경로 / 와일드카드 마스크 |
| `Ctrl+Backspace` | 이전 디렉토리 |
| `Ctrl+X` | 종료 |

### 창과 대화상자

| 키 | 동작 |
| --- | --- |
| `Shift+F1` | 설정 (고정, 다른 키로 바꿀 수 없음) |
| `F10` | NCD 디렉토리 트리 |
| `F11` | QCD 빠른 디렉토리 |
| `F12` | 메뉴 |
| `F1` | 도움말 |

NCD 안에서는 `↑`/`↓` 이동, `←` 접기·부모로, `→` 펼치기, `Enter` 이동,
`F2` 다시 읽기, `F3` 드라이브 전환, `F6` 이름 변경, `F7` 생성, `F8` 삭제
(`Shift+F8` 은 영구 삭제), `F9` 디렉토리 크기.

압축 보기 안에서는 `Space` 로 항목을 지정하고 `a` 로 전체 지정, `x` 로 지정한 항목만
(지정이 없으면 전체) 풉니다.

### 설정

`Shift+F1` 설정 창에서 표시 옵션, 색상 테마(24개 항목 × 16색), 기능키, 글꼴 안내,
정보를 볼 수 있습니다. 테마·핫키·최근 대상·QCD 슬롯은 모두 한 파일에 저장됩니다.

```
~/.config/ndir/config.json      # 또는 $XDG_CONFIG_HOME/ndir/config.json
```

윈도우와 macOS 에서는 각 플랫폼의 설정 디렉토리를 사용합니다.

### 진단 도구

`keytest` 는 터미널이 실제로 어떤 키를 보내는지, 키티 키보드 프로토콜을 지원하는지
보여 줍니다. 특정 키가 이상하게 동작할 때 유용합니다.

```sh
./target/release/keytest            # 해석된 키 이벤트
./target/release/keytest --raw      # 들어온 바이트(16진수·ASCII)
./target/release/keytest --log k.log
```

이 문서의 스크린샷은 `--snapshot` 결과를 `tools/render_snapshot.py` 로 그린 것이라
언제든 다시 만들 수 있습니다.

```sh
./target/release/ndir --snapshot 116x30:/tmp/s.json --dir ~/somewhere
python3 tools/render_snapshot.py /tmp/s.json shot.png
```

## 참고 및 한계

- 압축은 **zip 만** 내장 지원합니다. rar, 7z, lzh 등은 다루지 않습니다.
- 삭제는 시스템 휴지통을 사용합니다. `delete_to_trash` 를 `false` 로 두면 일반 삭제도
  영구 삭제가 됩니다.
- 키티 키보드 프로토콜을 지원하지 않는 터미널에서는 `Ctrl+M` 이 `Enter` 와 구분되지
  않습니다. 이때는 `Ctrl+W` 로 이동하십시오.
- Ghostty 처럼 modifier 단독 입력을 전달하지 않는 터미널에서는 상단 바가 조합키를 눌렀을
  때 바뀝니다. 액션 바 오른쪽 배지가 현재 모드를 알려 줍니다
  (`kitty` / `combo` / `legacy` / `bar:off`).
- 실행 검증은 리눅스(Wayland, Ghostty)에서 했습니다. 윈도우와 macOS 는 `cargo check`
  로만 확인했으므로 실제 세션에서의 동작은 아직 검증되지 않았습니다.
- 한글 글리프 폭이 라틴 글자 폭의 정확히 2배인 고정폭 글꼴(D2Coding 등)을 쓰면 칸이
  어긋나지 않습니다. 폭이 1.84배 정도인 폰트는 한글만 간격이 어색해 보일 수 있습니다.

## 라이선스

MIT.

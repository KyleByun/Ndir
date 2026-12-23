# Ndir 서버 전송(SFTP) 기능 수행계획

작성: 2026-12-16 · 상태: 검토 대기

## 0. 요구사항

| # | 요구 |
| - | --- |
| R1 | 서버를 등록해 두고, 등록 시점에 바로 연결·인증·SFTP 사용 가능 여부를 검증 |
| R2 | id/pwd 를 안전하게 저장·사용. `~/.ssh` 의 호스트 정보·키·agent 를 활용할 수 있는지 |
| R3 | 지정한 파일(마크/현재 항목)들을 서버로 전송, 폴더는 재귀로 전송 |
| R4 | 로컬 폴더와 서버 폴더의 compare |
| R5 | 대량 전송이 빠를 것(병렬), 이어받기 가능, 덮어쓸 때 **먼저 지우지 않고** 전송이 끝난 뒤에만 교체(중간 실패로 깨진 파일이 남지 않을 것) |
| R6 | 원격 폴더 생성 / 폴더 이름 변경 / 파일 삭제 / 파일 이름 변경 |

## 1. 전송 방식 — 조사 결과와 선택

후보 두 가지를 프로브로 확인했다.

| 후보 | 장점 | 단점 |
| --- | --- | --- |
| **A. `russh` + `russh-sftp` (순수 Rust SFTP 내장)** | 파일별 오류를 정확히 받음, 병렬 채널, 오프셋 쓰기(이어받기), `posix-rename` 원자적 교체, 메타데이터 비교, 비밀번호 인증 in-process. 외부 프로그램 없음 | 바이너리 크기 증가(예상 +2~4MB), `tokio` 추가, 빌드 시간 증가, musl 타깃에 C 컴파일러 필요 |
| B. 시스템 `ssh`/`sftp` 실행 | 의존성 0 | 배치 스크립트 출력 파싱 취약(공백/줄바꿈 파일명), 병렬은 프로세스 여러 개, 비밀번호는 `SSH_ASKPASS`+`setsid` 우회가 필요, Windows 에는 `rsync` 없음 |

**A 를 추천한다.** 프로브(`/tmp/rprobe`, 임시) 결과:

- `russh 0.66` + `ring` 백엔드(기본 `aws-lc-rs` 는 cmake 필요 → `default-features = false, features = ["ring"]`):
  - `x86_64-pc-windows-gnu` 빌드 성공(15초). 패키지된 ring 은 pregenerated 오브젝트를 쓰므로 Windows MSVC 에서도 NASM/Perl 불필요.
  - `x86_64-unknown-linux-gnu` 빌드 성공.
  - `x86_64-unknown-linux-musl` 은 이 머신에 `x86_64-linux-musl-gcc` 가 없어 실패 →
    `CC_x86_64_unknown_linux_musl=cc AR_x86_64_unknown_linux_musl=ar` 로 빌드하면 **정적 링크 성공**(`statically linked` 확인).
    → `scripts/build_release.sh` 의 musl 빌드에 이 두 환경변수를 넣는다(또는 `musl-tools` 설치).
- `russh-sftp 4.0` 에 `posix_rename`(서버가 `posix-rename@openssh.com` 지원 시 원자적 교체, 미지원 판별 가능), `read_dir`, `set_metadata`, 파일 핸들 read/write 가 모두 있다.
- `russh` 에 `load_secret_key`, `check_known_hosts_path`, `AgentClient`(Unix 소켓 `SSH_AUTH_SOCK` · Windows named pipe `\\.\pipe\openssh-ssh-agent` · Pageant)가 있다.
- 추가 크레이트: `russh`, `russh-sftp`, `tokio`(rt/net/io-util/time), `aes-gcm`(+`zeroize`) — 비밀번호 볼트용.

## 2. 새 모듈 구조

| 파일 | 책임 | 대략 |
| --- | --- | --- |
| `src/ssh/mod.rs` | 공개 타입(`RemotePath`, `RemoteMeta`, `SshError`) | 60 |
| `src/ssh/ssh_config.rs` | `~/.ssh/config` 최소 파서(Host/HostName/User/Port/IdentityFile/Include) → 서버 등록 후보 | 150 |
| `src/ssh/connect.rs` | 연결·호스트키 검증·인증 순서(agent → 키 → 비밀번호), 오류 분류(auth/hostkey/dns/timeout) | 200 |
| `src/ssh/sftp.rs` | SFTP 래퍼: `list_dir`, `metadata`, `mkdir_p`, `rename`, `posix_rename`+폴백, `remove_file`, `remove_tree`, `open_partial`, `finish_file` | 300 |
| `src/ssh/transfer.rs` | 전송 계획(로컬 walk → 상대경로), 병렬 워커 N개, 충돌 정책, 이어받기 메타, 진행/취소, 요약·오류 | 450 |
| `src/ssh/compare.rs` | 로컬·원격 walk → `CompareRow{rel, local, remote, state}` 분류 | 200 |
| `src/servers.rs` | `ServerDef` 목록 `servers.json` 로드/저장(0600), 호스트키 지문, 연결 테스트 | 200 |
| `src/secret.rs` | 비밀번호 볼트(AES-256-GCM), 키 파일, 세션 캐시 | 150 |
| `src/remote_ui.rs` | Servers / ServerEdit / RemoteBrowse / RemoteCompare 모달 그리기 + 키 처리 | 700 |
| `src/task.rs` | `spawn_upload`, `spawn_remote_op`, `spawn_compare` — 기존 `TaskHandle`/`TaskMsg` 재사용 | +250 |
| `src/app.rs` / `input.rs` / `ui_dialogs.rs` | `Modal` 변형 4개, 메뉴·단축키 진입, draw_modal 분기 | +150 |

각 워커 스레드는 `tokio::runtime::Builder::new_current_thread().enable_all()` 을 만들고 `block_on` 으로 russh 를 돌린다(기존 `std::thread` + `mpsc` 패턴 유지 — UI 는 지금처럼 폴링).

## 3. 서버 등록과 연결 검증 (R1)

`ServerDef` 필드: `name`, `host`, `port`(22), `user`, `auth`(`agent`|`key`|`password`), `key_file`(선택), `remote_dir`(기본 원격 경로, 선택), `host_key`(지문, 선택).

- 서버 목록 창: `n` 추가, `e` 편집, `d` 삭제, `Enter` 원격 브라우저, `t` 연결 테스트.
- **Test**: TCP 연결 → 호스트키 확인 → 인증 → SFTP 서브시스템 → `realpath(".")` + 목록 1개. 결과를 한 줄로: `OK  kyle@192.168.0.10:22  home /home/kyle  key SHA256:xxxx` 또는 실패 원인(`Auth failed`, `Host key changed`, `DNS`, `timeout`).
- **호스트키**: `~/.ssh/known_hosts` 를 먼저 조회(`check_known_hosts_path`). 없으면 지문을 보여주고 "Trust" 확인 후 `servers.json` 에 지문을 저장. 저장된 지문과 다르면 **거부**(중간자 방지).
- **.ssh 가져오기**: `~/.ssh/config` 의 Host 별칭 목록을 보여 주고 `Enter` 로 폼에 채운다(HostName/User/Port/IdentityFile).

## 4. 자격증명 — `.ssh` 활용과 안전한 저장 (R2)

**`~/.ssh` 에서 가져올 수 있는 것**

| 항목 | 가능 | 방법 |
| --- | --- | --- |
| 호스트·사용자·포트·키 경로 | 예 | `~/.ssh/config` 파서 |
| 개인키(ed25519/rsa/ecdsa, OpenSSH/PEM) | 예 | `load_secret_key`; 암호화된 키는 passphrase 입력(세션 캐시) |
| ssh-agent | 예 | `SSH_AUTH_SOCK`(Unix), `\\.\pipe\openssh-ssh-agent`(Windows), Pageant |
| 호스트키 검증 | 예 | `~/.ssh/known_hosts` |
| 비밀번호 | **아니오** | OpenSSH 는 비밀번호를 `.ssh` 에 저장하지 않는다 → 별도 처리 |

**비밀번호 저장 정책(제안)**

1. 기본 인증은 **agent/키** — 저장할 비밀이 없다.
2. 비밀번호는 기본적으로 **저장하지 않는다**(세션 메모리 캐시만; 종료 시 사라짐).
3. 사용자가 "Save password" 를 켜면:
   - Windows: DPAPI(`CryptProtectData`, `windows-sys`)로 암호화해 `servers.json` 과 분리된 `secrets.json` 에 저장.
   - Linux/macOS: `~/.config/ndir/secrets.vault` — AES-256-GCM 암호문 + nonce. 암호화 키는 `~/.config/ndir/vault.key`(0600, 32바이트 랜덤).
   - 문서에 정직하게 명시: "설정 파일·백업 유출은 막지만, 같은 계정으로 도는 다른 프로그램까지 막지는 못한다."
4. 비밀번호는 `config.json`·로그·argv·환경변수에 절대 쓰지 않는다. 화면에는 마스킹(`••••`), 버퍼는 drop 시 `zeroize`.

## 5. 전송 엔진 (R3, R5)

**계획 단계** — 원본 = 마크된 항목 전체, 마크가 없으면 현재 항목(파일 1개 또는 폴더 전체).

- 로컬 walk 로 `(src_path, rel_path, size, mtime)` 목록과 폴더 목록을 만든다. 목표 원격 경로 = 선택한 원격 폴더 + rel.
- 심볼릭 링크: 파일 링크는 가리키는 파일의 내용을 복사한다. 폴더 링크는 순환을 막기 위해 따라가지 않고 결과에 알린다. 링크 보존 옵션은 후속.
- 빈 폴더도 원격에 만든다.

**병렬 전송**

- SSH 연결 1개를 열고 그 위에 SFTP 채널을 N개 연다(기본 **4**, 설정 1–16, `config.remote_streams`).
- 파일 하나 안에서는 청크 쓰기를 파이프라인(응답을 기다리지 않고 최대 8–16개 in-flight). 서버 `limits@openssh.com` 확장으로 최대 패킷(보통 32KB~256KB) 확인 후 그 크기로.
- 진행률: 바이트/파일 수, 현재 파일 이름, 속도(MB/s)·남은 시간(선택).

**이어받기**

- 전송 중 파일은 원격에서 `.{name}.ndir-part` 에 쓰고, 옆에 `.{name}.ndir-part.meta`(`{"size":로컬크기,"mtime":소스mtime}`)를 둔다.
- 같은 이름의 part 가 있고 meta 가 현재 원본과 일치하며 part 크기 < 원본 크기면 → 그 오프셋에서 **이어 쓴다**(append).
- meta 가 없거나 다르면(원본이 바뀜) part 를 버리고 처음부터.
- 취소(Esc)해도 part 는 남긴다 → 다시 실행하면 이어받는다.

**안전한 덮어쓰기 (요구사항의 핵심)**

1. 원격 기존 파일은 **절대 먼저 지우지 않는다**. 데이터는 전부 part 로 흐른다.
2. 완료되면 원격 크기 == 원본 크기를 확인한다(`metadata`). 다르면 실패로 기록하고 기존 파일은 그대로 둔다.
3. 교체: `posix-rename@openssh.com` 를 서버가 지원하면 `posix_rename(part → 원격이름)` 한 번으로 원자적 교체.
4. 미지원 서버는 로컬 `replace_with`/`stash` 와 같은 3단계: 기존 → `.{name}.ndir-bak-<pid>`, part → 이름, 성공 시 bak 삭제; 두 번째 단계 실패 시 bak 복원. 복원도 실패하면 bak 위치를 오류에 적는다.
5. 성공 후 `set_metadata` 로 원본 mtime 을 원격에 맞춘다(compare 가 불필요하게 "다름"을 보이지 않게).
6. 충돌 처리: 원격에 같은 이름이 있으면 로컬 복사와 같은 `Conflict` 창 — Overwrite / Overwrite all / Skip / Skip all / Cancel.
7. 오류/취소로 남은 `.ndir-part`·`.ndir-bak-*` 는 임시 이름이라 실제 파일을 가리지 않는다. 원격을 보여 줄 때(브라우저/compare)는 `.ndir-part`/`.ndir-bak-*` 를 기본 숨김 처리.

**오류·취소·보고**

- 파일 하나 실패는 그 파일만 실패로 기록하고 나머지를 계속한다(로컬 삭제 워커의 `partial` 보고와 같은 모델).
- 요약: `Upload done: 123 item(s), 2 failed` + 실패 경로/원인 목록 창(최대 20개 + "… N more").
- 연결이 끊기면 재연결 1회(백오프) 후 이어서; 그래도 실패하면 남은 파일을 실패로 기록.
- 검증 옵션 `verify_upload`(기본 꺼짐): 켜면 원격에서 다시 읽어 SHA-256 비교(느림).

## 6. 원격 브라우저와 관리 연산 (R6)

`Modal::RemoteBrowse` — 서버의 원격 폴더를 보여 주는 창:

- `Up/Down` 이동, `Enter` 내려가기, `Backspace` 상위, `Home` 홈(`realpath(".")`), 글자 점프, `.` 숨김 토글, `F2` 다시 읽기.
- `F7` 새 폴더(이름 입력), `F6` 이름 변경, `F8` 삭제(확인 창, 폴더는 재귀; 원격 삭제는 되돌릴 수 없다고 경고), `F5` 업로드 — 로컬에서 마크한 항목을 이 원격 폴더로.
- `Tab` = 로컬/원격 전환은 하지 않는다(로컬 목록은 그대로 뒤에 있고, 업로드 경로 선택 창은 따로).
- 목록 가져오기·mkdir·rename·delete 는 전부 워커 스레드에서 하고 UI 는 "Working…" 상태만 표시(원격은 지연이 있어 UI 를 막으면 안 된다).
- 이름 변경/삭제 결과는 같은 패턴(`tree_after_task`/`restore_*`)으로 창을 다시 읽는다.

## 7. Compare (R4)

- 진입: 메뉴/단축키 → 서버 → 원격 폴더(브라우저 또는 직접 입력) 선택. 로컬 쪽은 현재 폴더(또는 마크한 폴더 하나).
- 워커에서 로컬·원격 트리를 모두 걸어 **상대 경로 기준**으로 합친다.
- 분류: `Same` / `Local only` / `Remote only` / `Local newer` / `Remote newer` / `Size differs` / `Type differs`(폴더 vs 파일).
  - size 가 다르면 `Size differs`, 같으면 mtime(±2초 허용) 으로 newer 판정. `Deep`(양쪽 SHA-256) 옵션은 후속.
- 표시: 상태 마크(`=`, `+`, `-`, `L`, `R`, `≠`), 로컬 크기·시각, 원격 크기·시각, 이름. 스크롤·선택은 찾기 결과 창과 같은 방식.
- 동작: `r` 다시 비교, `Space` 선택, (후속) `u` 선택 항목 업로드.
- 대용량: 스캔 중 진행 표시(`Scanning… n files`), `Esc` 취소.

## 8. UI 진입과 키

- `F12` 메뉴에 `Server` 절: `Servers…`, `Upload to server…`, `Compare with server…`.
- 단축키(제안): `Ctrl+U` 업로드, `Ctrl+B` 원격 브라우저(서버 목록). 현재 `ctrl_char` 에 u·b 는 비어 있다. `Shift+S` 는 이미 size 정렬이므로 쓰지 않는다.
- 창 제목은 `[ Servers ]`, `[ Server ]`, `[ Remote ]`, `[ Compare ]` — 프로젝트 규칙(`[ Name ]  Key: action`).
- 업로드 흐름: 서버 선택 → 원격 경로 선택(원격 브라우저 + 아래 `Target:` 입력줄 — ChooseDir 와 같은 모양) → 충돌 창 → 진행 바(`Esc` 취소) → 요약/오류.

## 9. 저장 형식

`~/.config/ndir/servers.json` (0600):

```json
{"version": 1, "servers": [
  {"name": "nas", "host": "192.168.0.10", "port": 22, "user": "kyle",
   "auth": "agent", "key_file": null, "remote_dir": "/volume1/share",
   "host_key": "SHA256:..."}
]}
```

`config.json` 에 추가할 비밀 없는 설정: `remote_streams`(4), `verify_upload`(false), `remote_timeout_ms`(15000), `remote_skip_partial_files`(true).

## 10. 테스트 계획

- **단위**: ssh_config 파서, compare 분류(size/mtime/type/only), part·meta 이름 규칙, 볼트 암복호 왕복, Windows 로컬 경로 → 원격 경로 변환, 호스트키 지문 비교.
- **통합(로컬 sshd)**: 이 머신에 `/usr/sbin/sshd`·`ssh-keygen`·`sftp-server` 가 있다. 테스트가 임시 폴더에 host key·authorized_keys·sshd_config(임의 포트, `-D -f … -o PidFile=…`)를 만들고 `Stdio::null` + `Drop` 정리로 띄운다. sshd 가 없으면 skip.
  - 키 인증 연결, 잘못된 인증 실패, 호스트키 변경 거부
  - 파일 1개 업로드, 폴더 재귀(빈 폴더 포함), 원격 mkdir/rename/delete
  - 이어받기: 미리 만든 작은 `.ndir-part` + meta 에서 오프셋 재개, meta 불일치면 재시작
  - 안전한 덮어쓰기: 기존 파일 내용이 남아 있는지 확인, 전송 실패(읽기 불가 로컬 파일/권한 없는 원격 폴더) 시 기존 원격 파일이 그대로인지 확인
  - compare 분류 결과
- **UI**: `--snapshot` 으로 Servers / Remote / Compare 창 레이아웃 검증(기존 테스트 방식).
- **수동**: 대용량(수 GB) 중간에 연결을 끊고 재개, 병렬 1 vs 4 속도 비교, Windows MSVC 빌드 + 실제 서버.

## 11. 마일스톤

| 단계 | 내용 | 검증 |
| --- | --- | --- |
| M1 | 의존성·musl 빌드 스크립트 조정, `ssh/connect`(agent/key/password, known_hosts), `sftp` 래퍼, `servers.json`, Servers 모달 + Test + `.ssh/config` 가져오기 | 단위 테스트 + sshd 통합(연결/인증) |
| M2 | 전송 엔진: 계획, 단일 스트림 업로드, part+meta, 이어받기, 원자적 교체(2단계 폴백), 충돌 창, 진행바, 취소, 요약·오류 | sshd 통합(업로드/재개/덮어쓰기/실패 보존) |
| M3 | 병렬 N 스트림, 파이프라인 쓰기, limits, 속도 표시, verify 옵션 | 대용량 속도 측정 |
| M4 | RemoteBrowse: 목록, mkdir/rename/delete, Upload 경로 선택 | snapshot + sshd |
| M5 | Compare 창 | snapshot + sshd |
| M6 | 비밀번호 안전 저장(DPAPI/볼트), (선택) compare 에서 업로드 | 단위 + 수동 |
| M7 | README(en/ko) 갱신, 버전·릴리스 | 빌드 3타깃 |

M1–M2 가 최소 동작(marked 파일/폴더 업로드 + 안전한 덮어쓰기). M3 이후가 성능·편의.

## 12. 결정이 필요한 것

1. **전송 방식**: russh 내장 SFTP(A, 추천) vs 시스템 ssh/sftp 호출(B).
2. **비밀번호 저장**: (a) 기본 저장 안 함 + "Save" 시 DPAPI/Linux 키파일 볼트(추천) / (b) 항상 OS 키체인만(없으면 저장 불가) / (c) 마스터 비밀번호로 잠근 볼트.
3. **compare 후 동작**: 표시만(추천: 1차는 표시+선택 업로드) vs 자동 동기화(업로드/다운로드 미러).
4. **다운로드(서버→로컬)** 를 1차 범위에 넣을지 — 추천: 업로드·관리·compare 먼저, 다운로드는 같은 엔진으로 후속.
5. `musl` 빌드에 필요한 `CC_x86_64_unknown_linux_musl=cc` 를 스크립트에 넣는 것(또는 `musl-tools` 설치) 승인 여부.

## 13. 추가 확정 사항 (2026-12-16 사용자 결정)

### 결정 요약

1. 전송 방식: **russh + russh-sftp 내장(A)**.
2. 비밀번호: 기본 저장 안 함, 사용자가 Save 를 켜면 Windows DPAPI / Linux·macOS 키파일 볼트.
3. compare 후 동작: **표시 + 선택 업로드**.
4. 다운로드(서버→로컬)는 후속. 1차는 업로드·원격 관리·compare.
5. `scripts/build_release.sh` 에 `CC_x86_64_unknown_linux_musl=cc`, `AR_x86_64_unknown_linux_musl=ar` 를 넣는다.

### 서버 설정 화면 — Settings > Network 탭

- `F12` 메뉴의 **Tools > Network servers** 가 **Settings 창의 Network 탭으로 바로 연다**
  (`SettingsTab::Network`, 탭 순서는 `Display / Colors / Shortcut / Network / Font / About` —
  "Shortcut 아래 Network").
- Network 탭 내용(오른쪽 본문):
  - **맨 위 상단: `+ Add server` 버튼** — `Enter`(또는 클릭)로 새 서버 편집 팝업.
  - 그 아래 서버 목록: `이름  user@host:port  [auth]`. 선택 줄이 커서 행(`Enter` 로 편집 팝업).
  - 목록 아래(항목 끝): `n` 추가, `e`/`Enter` 편집, `d` 삭제, `t` 연결 테스트,
    `i` `.ssh/config` 가져오기. 화면 맨 아래 힌트 줄에 키 안내.
- 항목을 클릭하거나 `Enter` 를 누르면 **서버 편집 팝업**(별도 `Modal::ServerEdit`)이 열린다.
  - 필드: Name, Host, Port, User, Auth(`agent` | `key` | `password`), Key file, Password,
    Save password(체크), Remote dir.
  - 필드 이동 `Tab`/`Up`/`Down`, 값 편집은 `Enter`(입력줄), `Ctrl+S`/`Save` = 저장 전에
    **연결 테스트를 먼저 수행**하고 성공하면 저장 + 호스트키 지문 기록, 실패하면 이유 표시.
  - `Esc` 닫기(변경 저장 안 함). 삭제(`d`)는 확인 창.
  - 편집 팝업은 `back` 으로 Settings(Network 탭) 상태를 보관한다.

### Alt-N — 서버로 복사 (선택/현재 항목 업로드)

`Alt-N` 을 누르면 **네트워크 서버 선택 화면**(`Modal::ServerPick`)이 뜬다:

1. 서버 목록(등록된 서버; `n` 으로 새 서버 등록 → 편집 팝업). 선택 후 `Enter`.
2. 자격증명이 없으면(비밀번호 인증이고 세션 캐시에 없으면) **id/pwd 입력** 단계
   — user 는 저장값으로 미리 채우고, password 를 묻는다. `Enter` 인증.
3. 연결 후 **원격 폴더 선택**(`Modal::RemotePick`) — 목록 보기는 **기존 NCD 트리 그대로**
   (같은 모양·같은 키: `Up/Down`, `Left` 접기/상위, `Right` 펼침, `Enter` 이동, `.` 숨김,
   `F2` 다시 읽기, `F3` 드라이브(로컬 전용), `F6` 이름 변경, `F7` 폴더 생성, `F8` 삭제,
   `F9` 크기). 이 창에서 **폴더 생성/삭제/이름 변경**이 가능하다.
   아래 `Target:` 줄(`Tab` 포커스)에 원격 경로를 직접 입력해도 된다.
4. `Enter` 로 폴더를 고르면(또는 `Target` 확정) **복사 전에 비교**가 자동으로 시작된다.
   - 로컬 쪽 = 현재 폴더, 또는 **폴더 하나를 마크해 두었으면 그 폴더**(폴더가 아니면 그
     파일들의 부모 폴더, 비교 범위를 해당 항목으로 좁힌다).
   - 결과 창(compare)에서 변경분(`Local newer / Local only / Size differs / Type differs`)만
     복사할지, **모두** 복사할지 고른다(`c` = changed only, `a` = all, `Esc` 취소).
   - 대상 폴더 자체(폴더를 마크한 경우)는 원격 `Target` 폴더 *아래에* 같은 이름으로
     만들어지는 것이 아니라, 마크한 폴더의 **내용**이 원격 `Target` 로 들어간다.
     (로컬 복사와 같은 규칙: 폴더를 복사하면 대상 안에 폴더 이름이 생기지만, 여기서는
     "이 폴더와 서버 폴더를 동기화" 라는 의미가 분명하도록 폴더 이름을 유지한다 —
     선택이 폴더 1개면 `Target/<폴더이름>/…` 로 복사한다.)
5. 충돌 창(Overwrite / All / Skip / Skip all / Cancel) → 진행 바(`Esc` 취소) → 요약/오류.

- `Alt-N` 이 이미 쓰이는지 확인 필요: 현재 `Alt-F`(찾기 기록)만 있고 `Alt-N` 은 비어 있다.
- `Alt-N` 후 비교 단계는 compare 창(`Modal::Compare`)을 재사용하고, 하단에 `c`/`a` 힌트를
  표시한다.

### 단계 재조정

| 단계 | 내용 |
| --- | --- |
| M1 | 의존성·musl 빌드 env, 연결·인증·known_hosts, SFTP 래퍼, `servers.json`, Settings Network 탭 + 편집 팝업 + 연결 테스트 + `.ssh/config` 가져오기 |
| M2 | compare 코어(로컬/원격 walk·분류), 업로드 엔진(part+meta·이어받기·원자적 교체·충돌·진행·취소) + 단일 스트림 |
| M3 | Alt-N 흐름: 서버 선택 → id/pwd → 원격 폴더 선택(NCD) → 자동 compare → changed/all 선택 → 업로드 |
| M4 | 병렬 N 스트림·파이프라인 쓰기·limits·속도 표시·verify 옵션 |
| M5 | 원격 관리 연산(F6/F7/F8) — RemotePick 안에서 완성 |
| M6 | 비밀번호 볼트(DPAPI / 키파일 AES-GCM) |
| M7 | compare 창 단독 진입(메뉴), README(en/ko), 릴리스 |


## 14. 진행 현황 (2026-12-16)

| 단계 | 상태 | 내용 |
| --- | --- | --- |
| M1 | 완료 | 의존성(russh 0.66 ring, russh-sftp 4, tokio, aes-gcm, zeroize), `build_release.sh` musl CC env, `ssh/connect`(agent/key/password, known_hosts + 저장 지문), `ssh/sftp`, `ssh/ssh_config`, `servers.json`, Settings > Network 탭 + 서버 편집 팝업 + 연결 테스트 + `.ssh/config` 가져오기 |
| M2 | 완료 | `ssh/compare`(walk·분류·upload_plan), `ssh/transfer`(part+meta, 이어받기, posix-rename 또는 백업 3단계 교체, 크기 확인, 충돌 규칙, 진행/취소, 요약·오류) |
| M3 | 완료 | Alt-N 흐름: ServerPick → ServerAuth(비밀번호만) → RemotePick(NCD 모양 트리, Target 줄) → 자동 compare → c(변경분)/a(전체) → 업로드 |
| M4 | 부분 | 쓰기 파이프라인(16 in-flight, 32 KiB)은 russh-sftp 기본으로 사용. **파일 여러 개 병렬 전송은 미구현**(순차). 속도 표시·verify 옵션 미구현 |
| M5 | 완료 | RemotePick 안에서 F6 rename / F7 mkdir / F8 delete(하위 재귀, 기준·홈 폴더 보호, y/n 확인) |
| M6 | 완료 | `secret.rs`: AES-256-GCM 볼트(`secrets.vault` + 0600 `vault.key`). Save password 를 켠 서버만 저장, 저장된 비밀번호가 있으면 Alt-N 에서 로그인 창을 건너뛴다 |
| M7 | 완료 | README(en/ko) 에 서버 절·Alt-N·안전 규칙·볼트 한계 추가, Help 목록 추가 |

### 검증

- 단위: ssh_config 파서, compare 분류/업로드 계획, walk_local, 서버 저장, 볼트 암복호, part/meta 이름, remote 경로 정규화, 원격 UI 상태.
- 통합(로컬 sshd 임시 기동, `src/ssh/test_sshd.rs`): 키 인증 성공/실패, 비밀번호 필요 오류, 저장 지문 일치/불일치, SFTP 목록·mkdir·rename·delete, 업로드(폴더+파일, 교체, 실패 시 기존 파일 보존, 이어받기, meta 불일치 재시작, Skip 충돌), compare, Alt-N 전체 흐름(폴더/선택 파일), 원격 폴더 생성·삭제 키 조작, 비밀번호 서버 로그인 단계.
- `cargo check --target x86_64-pc-windows-gnu`, `cargo check --target x86_64-unknown-linux-musl`(CC env) 경고 0.

### 미구현 / 후속

1. 파일 여러 개 병렬 전송(M4) — 순차 업로드, 파이프라인 쓰기만.
2. 업로드 후 해시 검증 옵션(`verify_upload`).
3. SFTP 다운로드(서버 → 로컬), compare 에서 선택 다운로드.
4. Deep compare(양쪽 SHA-256).
5. Windows DPAPI 저장(현재는 Linux 와 같은 AES 볼트).
6. 원격 세션 유휴 재연결(연결이 끊기면 다음 작업이 실패로 보고된다).

## 15. C4 리뷰 지적 반영 (2026-12-16)

| # | 지적 | 수정 |
| --- | --- | --- |
| 1 | 이어받기가 다른 내용의 part 를 정상 파일로 확정 | 이어받기 전에 `part_matches_source` 가 part 앞 `offset` 바이트를 로컬 원본의 같은 구간과 스트리밍 비교한다. 다르면 part 를 버리고 0부터 다시 보낸다. 회귀 테스트: 같은 원본 이어받기(`0123456789`), 다른 내용 part, 같은 size/mtime 의 다른 원본, `part_matches_source` 단위 |
| 2 | 확인되지 않은 호스트키로 인증부터 수행 | `accept_new` 를 없앴다. 처음 보는 호스트키는 `HostKeyUnknown(지문)` 으로 **핸드셰이크 단계에서** 끝나고 `authenticate` 는 호출되지 않는다. 편집 팝업은 지문을 보여 주고 `y`(신뢰, 지문 저장 후 재시도)/`n`, Alt-N 흐름은 Yes/No 확인 창(`ConfirmAction::TrustHostKey`) → 지문을 servers.json 에 저장하고 다시 연결. 테스트: 미지의 키는 인증 전에 멈춤(틀린 키도 같은 결과), 신뢰 후 연결, Alt-N 신뢰/거부 두 흐름, 서버 목록 거부 시 미저장 |
| 3 | 교체 실패 후 복원 실패를 숨김 | `replace_three_step` 이 복원 결과를 확인한다. 복원 성공은 "the old file was restored", 복원 실패는 백업 경로를 담아 "restoring the old file failed … kept at <backup>" 로 알리고 백업을 지우지 않는다. `posix_rename` 이 Err 면(지원하는데 실패) 3단계로 내려가지 않고 오류를 그대로 보고. 테스트: 복원 성공/복원 실패(백업 경로·파일 보존) |
| 4 | 비교 중 읽지 못한 하위 폴더를 조용히 뺌 | `walk_local`/`walk_remote` 가 `(entries, warnings)` 를 돌려주고 경로·이유를 모은다. `CompareResult.warnings` → compare 창 노란 줄("this compare is incomplete"), 업로드 요약과 결과 창에 건수·경로 표시. 테스트: 로컬/원격 권한 오류 경고, 요약·Info 전달 |
| 5 | 0바이트 파일 업로드 실패 | 0바이트 원본은 빈 part 를 실제로 만들어(`create_empty_part`) 교체한다. 신규/기존 파일 덮어쓰기 테스트 |
| 6 | 마지막 파일 취소가 실패로 표시 | `UploadErr::{Cancelled, Failed}` 로 구분, 쓰기 루프의 취소는 `Cancelled` 로 전파되어 `Upload cancelled: … failed` 와 기존 오류·건수를 함께 보고. 테스트: 취소-전-시작, 첫 파일 실패 후 둘째 파일 취소, `upload_file` 직접 취소 |

검증: `cargo test --locked` 206 passed(위 신규 테스트 포함), linux·windows-gnu·linux-musl `cargo check` 경고 0.

## 16. C5 리뷰 지적 반영 (2026-12-16)

| # | 지적 | 수정 |
| --- | --- | --- |
| 2 | 이어받기 검증 중 취소해도 원격 파일이 교체될 수 있음 | `part_matches_source` 가 취소를 확인한다(`part_matches_source_with(cancel)` → `Err(UploadErr::Cancelled)`). 청크마다 확인하고, 교체 직전에도 한 번 더 확인한다(완성된 part 를 검증만 하고 지나가는 경우 포함). 테스트: 비교 도중 취소 주입(`part_verification_reports_cancel_mid_compare`), 완성된 part + 취소 → 기존 원격 파일 유지(`cancelled_verification_keeps_the_existing_remote_file`) |
| 3 | 선택 항목 비교에서 기준 폴더 읽기 오류가 필터에 버려짐 | 경고를 `WalkWarning{side, rel, message}` 로 구조화. `in_scope(names)` 는 `rel == ""`(기준 폴더 자체)이면 항상 유지한다. 테스트: `scope_filter_keeps_base_folder_warnings`, `compare_keeps_base_folder_errors_for_a_selected_name` |
| 4 | 좁은 터미널에서 호스트키 지문이 잘린 채 y 신뢰 | 서버 편집 팝업은 지문을 아래 영역에 줄바꿈해 전체를 표시(높이도 줄 수에 맞춰 늘림). 확인 창은 `wrapped_line_count` 로 줄바꿈된 줄 수만큼 높이를 계산. 테스트: `unknown_host_key_shows_the_full_fingerprint_in_a_narrow_terminal`(44/60/100칸), `confirm_popup_counts_wrapped_lines` |
| 1 | 배포 바이너리에 C4/C5 수정 미반영 | `scripts/build_release.sh` 로 0.15.2 재빌드(linux-musl·windows-gnu·native). 새 문자열(`restoring the old file failed`, `this compare is incomplete`, `Unknown host key`)이 두 바이너리에 있음을 확인 |

검증: `cargo test --locked` 212 passed, 3타깃 `cargo check` 경고 0, `bin/ndir-linux-x86_64 --version` = 0.15.2.

## 17. C6 리뷰 지적 반영 (2026-12-16)

| # | 지적 | 수정 |
| --- | --- | --- |
| 1 | 높이 낮은 터미널에서 지문 없이 `y` 신뢰 가능 | 호스트키 확인 중에는 서버 필드 대신 **전용 확인 화면**(`draw_trust_confirm`)을 그린다. `trust_prompt_text` + `trust_layout(screen_w, screen_h, text)` 로 전체 문장이 들어가는지(`fits`) 계산하고, 들어가지 않으면 지문 대신 "Window too small … resize" 안내만 그리며 `y` 승인을 거부한다(`input.rs` 의 `key_server_edit`). 입력 처리와 그리기가 같은 `trust_layout` 을 쓴다(App.screen 을 ui::draw 에서 갱신). 테스트: 80×7/80×6/20×12 에서 지문 일부도 안 보이고 상태에 too small, 80×13·44×16·60×20·100×30 에서 지문 전체 표시, `trust_y_needs_the_whole_fingerprint_on_screen`(80×6 거부 → 80×20 승인) |
| 2 | 비교 경고의 경로·원인을 업로드 없이 확인할 수 없음 | compare 창에 `w: warnings` 키 추가 — `warnings_report(warnings, width)` 가 모든 경고의 경로와 원인을 폭에 맞춰 줄바꿈해 메시지 창으로 보여 준다(스크롤, Esc 로 compare 창 복귀). 전송 대상이 없어 "nothing to upload" 로 바뀐 뒤에도 열린다. 테스트: `warnings_report_lists_every_path_and_reason_without_truncation`, `compare_w_opens_the_full_warning_list_without_uploading`, `compare_window_shows_the_warnings_key_when_incomplete` |

검증: `cargo test --locked` 217 passed, 3타깃 `cargo check` 경고 0, `build_release.sh` 로 0.15.3 재빌드.

## 18. C7 리뷰 지적 반영 (2026-12-16)

| # | 지적 | 수정 |
| --- | --- | --- |
| 1 | Alt-N 호스트키 확인창(Modal::Confirm)은 지문이 잘려도 Enter/Y 승인 | `remote_ui::confirm_trust_layout(screen_w, screen_h, message)` 로 `draw_confirm` 의 실제 계산(폭 62·안쪽 w-4·줄바꿈 줄 수)과 같은 fit 판정을 한다. `key_confirm` 은 `TrustHostKey` 일 때 `fits` 가 아니면 Enter/Y 를 무시하고, `draw_confirm` 은 그 경우 지문 대신 resize 안내 + `Esc/N No` 만 그린다. 테스트: 80×6 에서 y/Enter 거부·지문 미저장·재연결 없음, 100×24 에서 Enter 승인 후 RemotePick |
| 2 | 좁은 화면·크기 변경 시 경고 상세 글자 잘림 | 경고 상세를 논리 줄(`compare::warnings_lines`)로 열고 `MessageState::wrapped` 로 표시 시점마다 실제 안쪽 폭으로 다시 접는다(`wrap_warning_lines`). `message_inner_width` 를 `draw_message` 의 popup 폭 계산과 같은 식으로 맞추고 `draw_message` 도 그 함수를 쓴다. 테스트: 30×40·44×30·100×24 렌더에서 모든 경로·원인이 보임, `message_inner_width(30)=18`, `message_inner_width(100)=86` |
| 3 | `wrap_text` 가 연속 공백을 합침 | 공백 덩어리·단어를 번갈아 토큰으로 만들어 공백을 하나도 잃지 않게 다시 썼다(`space_tokens`/`wrap_paragraph`). 테스트: `wrap_text` 를 10/14/20/30 폭으로 접어도 이은 문자열이 원문과 같음, 연속 공백 경로가 경고 줄·보고서에 그대로 남음 |

부수 수정: `secret.rs` 테스트가 전역 `NDIR_CONFIG_DIR` 환경변수를 바꿔 병렬 테스트의 설정 경로를 흔들던 간헐 실패(`alt_n_key_opens_the_server_picker` 의 `servers::save` NotFound)를 없앴다 — 볼트 함수에 폴더 인자를 받는 `*_in` 내부 함수를 두고 테스트는 환경변수 없이 그 폴더를 쓴다.

검증: `cargo test --locked` 221 passed(5회 연속), 3타깃 `cargo check` 경고 0, `build_release.sh` 0.15.4.

## 19. 서버 편집 창 필드 정리 (2026-12-16)

- 인증 방식에 따라 필드가 달라진다(`remote_ui::fields_for`):
  - `agent`: Name, Host, Port, User, Auth, Key file(에이전트에 키가 없을 때만 쓰는 선택 폴백), Remote dir — 비밀번호 칸 없음.
  - `key`: Name, Host, Port, User, Auth, Key file, Remote dir.
  - `password`: Name, Host, Port, User, Auth, Password, Save password, Remote dir — **Key file 숨김**.
- Key file 칸에서 Enter → `KeyPicker`: `~/.ssh` 에서 찾은 개인키(`-----BEGIN` 으로 시작하는 파일,
  `.pub`/비-키 파일 제외) + `(auto)`(비우면 id_ed25519 → id_ecdsa → id_rsa) + `(type a path…)`.
  `connect::list_private_keys_in(dir)` 로 목록을 만들고 단위 테스트로 제외 규칙 확인.

## 20. C9 리뷰 지적 + 서버 편집 UI 개선 (2026-12-16)

| 항목 | 수정 |
| --- | --- |
| C9 #1 선택기가 기존 사용자 지정 키를 `(auto)` 로 바꿈 | `KeyPicker::load(current, auth)` 가 현재 경로를 `~` 펼쳐 목록과 비교하고, 목록 밖이면 `(auto)` 다음에 그 경로를 넣어 선택한다. 그냥 Enter 를 눌러도 기존 경로가 유지된다(`same_key_path` 로 canonicalize 비교). 테스트: `key_picker_keeps_a_custom_current_path_and_expands_home`, `server_edit_key_field_opens_the_key_picker`(재오픈 → 현재 항목 선택 → Enter 유지 → Up+Enter 로 auto) |
| C9 #2 agent `(auto)` 설명과 실제 동작 불일치 | `connect::authenticate` 의 Agent 경로가 에이전트 실패 후 Key file(지정 또는 `~/.ssh` 기본 키 `id_ed25519`·`id_ecdsa`·`id_rsa`)로 시도한다. 선택기의 `(auto)` 설명도 인증 방식별로 다르다(agent: "agent first, then ~/.ssh default keys", key: "id_ed25519, id_ecdsa, id_rsa"). 테스트: `key_picker_auto_label_matches_the_auth_method` |
| C9 #3 인증서·공개키가 개인키 목록에 들어감 | `list_private_keys_in` 이 첫 줄이 `-----BEGIN … PRIVATE KEY-----` 인 파일만 고른다(`is_private_key_header`). CERTIFICATE / PUBLIC KEY / RSA PUBLIC KEY 제외. 테스트 확장 |
| 사용자 요청: 인증 방식 선택 시 팝업 하단 안내 | `remote_ui::auth_hint(auth)` + `draw_server_edit` 가 필드 아래·상태 줄 위에 줄바꿈해 표시(높이도 자동). 테스트: 렌더에서 `ssh-add` / `private key file` / `encrypted in the vault` 확인 |
| 사용자 요청: `s` 저장 후 Network 서버 추가 화면으로 복귀 | Settings Network 탭에서 `open_server_edit` 를 부르는 시점에 `self.modal` 이 이미 `Modal::None`(handle_key 가 꺼낸 상태)이라 복귀 창이 `None` 으로 저장돼 **파일 목록으로 나가던 버그**를 고쳤다. key_settings Network 분기와 network_tab_key n/e 가 `Settings` 를 `return_modal` 에 보관하고, `open_server_edit` 는 현재 창이 `None` 이면 기존 `return_modal` 을 덮지 않는다. 테스트: `network_add_server_esc_returns_to_the_network_tab`, `saving_a_server_returns_to_the_network_list`(sshd 로 실제 저장 → Settings Network 탭의 목록에 서버가 보임) |

검증: `cargo test --locked` 231 passed, 3타깃 `cargo check` 경고 0, 0.15.6 빌드.

## 21. 원격 드라이브 표시 + 파일 복사는 compare 생략 + 비교 취소 (2026-12-16)

- **드라이브 목록**: `sftp::list_drives(home)` — Windows 서버(홈이 `C:/…` 또는 Win32 OpenSSH 의
  `/C:/…`)는 실제 있는 드라이브 문자를 `C:/` 형태로, 그 밖은 `/` 와 마운트 지점
  (`/Volumes/*`, `/mnt/*`, `/media/*/*`, `/run/media/*/*`)을 돌려준다. `RemoteInfo.drives` 로
  세션에서 UI 로 전달.
- `RemoteTree` 를 다중 루트로 바꿨다: 드라이브마다 최상위 행(2개 이상이면 NCD 처럼), 현재
  폴더가 속한 드라이브를 펼쳐 경로 사슬을 만들고 선택을 맞춘다. `F3` 은 다음 드라이브로
  옮기며 아직 안 읽은 드라이브면 목록을 요청한다. 드라이브 루트는 F6/F8 로 이름 변경·삭제 불가.
- Windows 드라이브 경로 지원: `normalize_remote("d:") = "d:/"`, `remote_join`, `remote_parent`,
  `remote_name`, `mkdir_all`(드라이브 루트에서 시작), `normalize_windows_root("/C:/…")`.
- **파일만 골랐을 때 compare 생략**: `TransferFlow.has_folder` — 폴더가 하나라도 있으면 compare
  후 c/a 선택, 파일만이면 `accept_remote_target` 이 `begin_upload_files` 로 바로 업로드(충돌 창은
  기존대로). 이전에는 단일 파일 복사에도 cwd 전체를 walk_local 해(홈 디렉터리) 오래 걸리고
  compare 창이 떴다.
- **비교 중 Esc**: RemotePick 이 busy 인 동안 Esc 를 누르면 `CompareJob.cancel` 로 취소하고
  busy 를 푼다. 이전에는 busy 상태에서 모든 키를 무시해 멈춘 것처럼 보였다.
- 테스트: `remote_tree_lists_drives_like_ncd`, `remote_tree_single_drive_has_no_cycle`,
  `drive_label_shows_the_letter_for_windows_roots`, `windows_drive_paths_keep_their_root_slash`,
  `alt_n_file_selection_uploads_without_compare`, `esc_cancels_a_running_compare`.

검증: `cargo test --locked` 237 passed, 3타깃 `cargo check` 경고 0, 0.15.7 빌드.

## 22. C11 리뷰 지적 반영 (2026-12-16)

| # | 지적 | 수정 |
| --- | --- | --- |
| 1 | 파일 일부 누락을 알리지 않고 업로드 | `UploadPlan.missing` 추가 — `begin_upload_files` 가 읽지 못한 선택 파일의 `이름: 이유`를 모아 넘기고, `upload_all` 이 `errors` 를 `missing` 으로 시작해 요약(`N failed`)과 결과 창에 남긴다. 모두 실패하면 상태 줄에 이유까지 표시. 테스트: `upload_reports_missing_local_files_as_failures`, `alt_n_file_selection_reports_a_file_that_disappeared` |
| 2 | 사슬 노드가 loaded=true 라 형제 폴더를 못 봄 | `RemoteTree::new` 의 경로 사슬 노드를 `loaded = false` 로 둔다 — 펼칠 때 `expand()` 가 목록 요청 경로를 돌려주고 `set_children` 이 전체 자식을 채운다(원래 사슬 노드의 펼침 상태는 경로 매칭으로 유지). 테스트: `remote_tree_chain_nodes_list_their_real_children` |
| 3 | Unix 마운트에서 F3 순환 실패 | `cycle_drive` 가 `current_drive_id()`(가장 긴 일치 `drive_of`)로 소속 드라이브를 찾는다. 테스트: `remote_tree_cycle_drive_uses_the_longest_matching_drive` |
| 4 | 비교 취소 후 SSH 연결 시도 | `run_compare` 가 시작 전·로컬 순회 후·`Connection::open` 후·`open_sftp` 후에 `cancel` 을 확인해 연결·인증을 더 진행하지 않고 빈 결과로 끝난다. 테스트: `cancelled_compare_does_not_try_to_connect`(취소 상태에선 아무도 안 듣는 포트로도 Ok, 취소 안 됐을 땐 Err) |

검증: `cargo test --locked` 242 passed, 3타깃 `cargo check` 경고 0.

## 23. C13 리뷰 지적 반영 (2026-12-17)

| # | 지적 | 수정 |
| --- | --- | --- |
| 1 | 원격 상위 폴더를 차례로 펼치면 응답이 화면 밖 옛 노드에 쌓임 | `RemoteTree::reachable_node`(드라이브에서 내려가 화면에 붙은 노드만 경로로 찾기) 추가. `set_children`·`mark_failed` 가 그 노드를 쓰고, 자식은 이전 자식/화면 노드에 같은 경로가 있으면 **새 노드를 만들지 않고 재사용**한다(경로당 노드 하나). 테스트: `remote_tree_responses_land_on_the_visible_node`(`/` → `/home` 순서로 펼침, 형제 표시, 실패 후 재시도) |
| 2 | 누락이 6개 이상이면 앞 5개만 보이고 전부 누락이면 한 줄 상태로 잘림 | `summarize` 가 실패·경고를 자르지 않고 전부 `TaskMsg::Info`(스크롤 가능한 상세 창)로 보낸다 — `Failed (N):` 머리줄 + 전 항목. 전부 누락이면 한 줄 상태 대신 `Nothing to upload` 상세 창을 고르기 창 위에 띄운다(`open_message_over`, Esc 로 복귀). 테스트: `upload_reports_every_missing_file_not_just_five`(7개), `alt_n_all_missing_files_open_the_detail_window`(6개 전부 누락) |

검증: `cargo test --locked` 245 passed, 3타깃 `cargo check` 경고 0.

## 24. C14 리뷰 지적 반영 (2026-12-17)

| # | 지적 | 수정 |
| --- | --- | --- |
| 1 | 최상위 드라이브 행(`/mnt/a`)이 같은 경로의 하위 폴더 노드로 덮여 이름·깊이가 망가짐 | 목록 응답을 **요청한 노드 번호**로 연결한다. `RemoteTree::expand()`·`cycle_drive()` 가 `(노드 번호, 경로)` 를 돌려주고, `RemotePickState.pending_list`·`refresh_path` 가 노드 번호를 함께 보관한다. `set_children(node_id, …)`·`mark_failed(node_id)` 는 경로 조회 대신 그 노드만 다루며, 자식 재사용은 **그 노드의 이전 자식 중 같은 경로**로만 한다(전역 경로 조회 제거). `RemoteTree.root_id` 로 기준 폴더/`reset` 노드를 알고, `parent_id()` 로 삭제·이름 변경 뒤 다시 읽을 부모 노드를 찾는다. `RemoteEvent::Listed` 의 `path` 필드는 더 이상 쓰이지 않아 제거. 테스트: `remote_tree_keeps_drive_rows_separate_from_child_rows`(드라이브 3개 + `/mnt` 펼침 → 드라이브 행 이름·깊이 유지, 하위 `a` 는 별도 노드 depth 2, F3 순환 확인) |

검증: `cargo test --locked` 246 passed, 3타깃 `cargo check` 경고 0.

## 25. 네트워크 창(도킹 패널) + Ctrl-C 복사 (2026-12-17)

Alt-N 이 모달 연속(서버 선택 → 원격 폴더 고르기)으로 화면을 덮어 로컬 목록을 볼 수 없던
것을 **오른쪽/하단에 붙는 네트워크 창**으로 바꿨다.

- **배치** — `ui::split_net_pane`: 목록 영역 폭이 120칸 이상이면 오른쪽(폭 = 절반, 40..90),
  아니면 하단(높이 = 절반, 8..18). 로컬 목록은 왼쪽/위에 그대로 남는다.
- **상태** — `Modal::RemotePick` 제거, `App.net: Option<RemotePickState>`(패널),
  `App.net_focus`(키 포커스), `App.net_pick_target`(Ctrl-C 목적지 고르기) 로 옮겼다.
  `RemoteEvent::Listed`/`Op` 와 `remote_list`/`remote_send_list` 는 `self.net` 을 쓴다.
  `CompareState.back` 제거(비교 창을 닫으면 네트워크 창으로 돌아간다).
- **Alt-N** — `open_net_window()`: 이미 열려 있으면 그 창으로 포커스, 아니면 서버 선택 →
  연결되면 창이 뜨고 로컬 목록 유지(`Modal::None`).
- **Ctrl-C** — `ctrl_char('c')`: 네트워크 창이 없으면 기존 로컬 복사, 있으면
  `begin_net_copy()` → 로컬 선택을 `flow` 에 담고(`armed`) 목적지 고르기 모드로 전환.
  창 안에서 Enter = 선택 폴더로 복사(폴더 포함이면 compare → c/a, 파일만이면 바로 업로드),
  Esc = 목적지 고르기 취소(창 유지). `accept_remote_target` 은 `armed` 가 아니면 거부한다.
- **포커스** — 로컬 목록에서 `Tab` → 창으로, 창에서 `Tab` → 로컬로. 창의 보기 모드 Enter 는
  폴더 접기/펼치기, `t` 는 Target 경로 입력, Esc 는 (고르기 중이면 취소, 아니면) 창 닫기.
- **그리기** — `ui_dialogs::draw_net_pane`: 포커스/고르기 중 테두리 색, 제목
  `Network <server>` / `Target folder — <server>`, 트리 + Target 줄 + 상태 줄.
- 테스트: `split_net_pane_goes_right_when_wide_and_bottom_when_narrow`,
  `net_pane_is_drawn_alongside_the_local_list`,
  `alt_n_opens_a_docked_network_window_with_the_local_list_usable`,
  `ctrl_c_is_local_copy_without_the_window_and_network_copy_with_it`,
  `accept_target_without_ctrl_c_does_not_upload`.

## 26. 양방향 파일 목록 + Ctrl-P 비교 (2026-12-17)

- **원격 창 = 파일 목록** — NCD 트리를 버리고 로컬 목록과 같은 모양의 원격 폴더 파일 목록으로
  바꿨다(`RemotePaneState`: path·entries·sel·marked·show_hidden·drives). 행 0 은 `..`(루트가
  아니면). `Enter` 로 폴더 열기, `Left`/`Backspace` 부모, `.` 숨김, `Space` 표시,
  `Ctrl-A` 전체 표시, `F2` 다시 읽기, `F3` 다음 드라이브, `F6`/`F7`/`F8` 관리, `t` 경로 이동,
  `Esc` 창 닫기. 목록 응답은 요청 번호가 맞을 때만 반영한다(`apply_list`).
- **양방향 복사(Ctrl-C)** — 포커스가 있는 창의 선택(표시한 것 또는 커서 항목)을 반대쪽 창의
  현재 폴더로 복사한다. 로컬 → 원격은 `spawn_upload_selection`(워커가 walk_local 로 계획),
  원격 → 로컬은 `spawn_download`(워커가 walk_remote 로 계획) — 다운로드 엔진 추가:
  part 파일 + `.meta` + 이어받기(원격 원본 앞부분과 바이트 비교) + 로컬 백업 3단계 교체,
  충돌 창은 업로드와 같은 `TaskMsg::Conflict` 를 쓴다. 폴더 하나만 고르면 같은 이름으로.
- **Ctrl-P 비교** — 포커스 창의 선택 항목(파일/폴더)을 `ComparePick` 으로 기억하고 반대쪽 창을
  고르기 모드(`Pick counterpart`)로 바꾼다. 반대쪽에서 같은 종류를 골라 `Enter` 하면
  파일-파일은 `compare_single_file`(크기·시각 규칙, 보기 전용), 폴더-폴더는 `spawn_compare`
  (결과 창에서 `c`/`a` 업로드). 종류가 다르면 안내만 하고 계속 고르게 하며 `Esc` 로 취소.
- **C16 리뷰 반영** — 비교 입력은 `CompareCtx`(진행 중)·`CompareState.upload`(완료 후)에
  스냅샷으로 고정해 복사 원본이 바뀌어도 섞이지 않는다. 새 복사/비교는 진행 중 비교를
  취소하고 결과를 버린다(`cancel_compare_job`). 목적지 선택 상태(`net_pick_target`/`armed`)를
  없애 업로드 뒤 Enter 로 같은 복사가 다시 시작되는 문제도 사라졌다.
- 제거: `RemoteTree`/`RemoteNode`/`RemoteVisibleRow`, `RemotePickState`, `TransferFlow`,
  `Modal::RemotePick`, `CompareState.back`.
- 테스트: `remote_pane_lists_files_and_dirs_with_a_parent_row`,
  `remote_pane_hidden_toggle_marks_and_copy_names`,
  `remote_pane_applies_only_its_own_list_response`, `remote_pane_cycles_drives`,
  `compare_pick_expects_the_same_kind_on_the_other_pane`,
  `net_pane_is_drawn_alongside_the_local_list`(파일 목록 렌더),
  `ctrl_c_copies_between_the_panes`, `remote_folder_selection_downloads_the_whole_folder`,
  `ctrl_p_compares_two_files_after_picking_the_other_side`,
  `ctrl_p_compares_two_folders_after_picking_the_other_side`,
  `starting_a_copy_cancels_the_running_compare`,
  `download_writes_files_including_empty_ones`, `download_conflict_can_skip_or_overwrite`,
  `download_reports_missing_remote_names`.

검증: `cargo test --locked` 255 passed, 3타깃 `cargo check` 경고 0, 0.16.6 빌드.

## 27. C17 리뷰 지적 반영 (2026-12-17)

| # | 지적 | 수정 |
| --- | --- | --- |
| 1 | 선택 파일만 복사해도 미선택 하위 폴더 전체를 먼저 탐색 | `compare::walk_local_names`·`walk_remote_names` 추가 — 고른 최상위 이름만 수집한다(고른 파일은 메타데이터만, 고른 폴더는 그 안만). 경고·누락도 선택 범위에만. `spawn_upload_selection`·`run_download` 가 선택이 있으면 이 경로를 쓰고 `filter_top_names` 필터를 없앴다. 테스트: `walk_local_names_collects_only_the_selected_items`, `walk_remote_names_collects_only_the_selected_items` |
| 2 | 업로드 완료 후 원격 목록이 갱신되지 않음 | `App.net_refresh` — 네트워크 창 흐름의 전송(Ctrl-C 업로드·다운로드, 비교 창 c/a 업로드)을 시작할 때 세우고 `TaskMsg::Done` 에서 원격 현재 폴더를 `remote_list` 로 다시 읽는다(실패·취소로 일부만 바뀐 경우도). 같은 폴더를 다시 읽을 때 `apply_list` 가 선택 이름·표시를 유지한다. 테스트: `upload_refreshes_the_remote_list`(새 파일·덮어쓴 크기) |
| 3 | 폴더 비교 중 새 파일 비교(Ctrl-P)를 시작해도 이전 비교가 살아 있음 | `finish_compare_files` 가 `cancel_compare_job()` 을 먼저 호출 — 이전 비교 작업을 취소·폐기해 늦게 온 결과가 새 창을 덮지 않는다. 테스트: `new_file_compare_cancels_a_running_folder_compare` |
| 4 | `cargo fmt --all -- --check` 실패 | `cargo fmt --all` 적용(기존 파일 포함 전체 포맷). 다운로드 part 파일 열기의 clippy 경고(`truncate` 미지정)도 `.truncate(false)` 로 명시 |

검증: `cargo test --locked` 259 passed, `cargo fmt --all -- --check` 통과, 3타깃 `cargo check` 경고 0.

## 28. C18 리뷰 지적 반영 (2026-12-17)

| # | 지적 | 수정 |
| --- | --- | --- |
| 1 | Ctrl-P 로 짝을 고르는 도중 이전 폴더 비교 결과가 창을 열 수 있음 | `start_compare_pick` 이 **유효한 고르기를 시작하는 순간** `cancel_compare_job()` 으로 진행 중 비교를 취소·폐기한다(선택·종류 확인 전에는 취소하지 않는다). `poll_compare` 도 `compare_pick` 이 있으면 결과를 버리고 창을 열지 않는다(이중 방어). 테스트: `ctrl_p_pick_cancels_the_running_compare_immediately`(고르기 시작 → 취소 플래그·job/ctx 제거·원격 창 재입력 가능 → 늦게 온 결과가 창을 열지 않고 고르기 모드 유지 → 반대쪽 선택 뒤 파일 비교 창) |

검증: `cargo test --locked` 260 passed, `cargo fmt --all -- --check` 통과, 3타깃 `cargo check` 경고 0.

## 29. C19 리뷰 지적 반영 (2026-12-17)

| # | 지적 | 수정 |
| --- | --- | --- |
| 1 | Ctrl-P(새 비교) 가 진행 중인 원격 작업의 잠금을 풀어 버림 | `cancel_compare_job` 은 **비교가 소유한 잠금만** 푼다 — `compare_owns_busy(pane)`(busy && pending 없음 && refresh_path 없음)일 때만 `busy=false`. 폴더 생성·이름 변경·삭제(`refresh_path`)·목록 요청(`pending`)의 잠금은 유지. `poll_compare` 도 완료 시 `busy = pending.is_some() \|\| refresh_path.is_some()` 로 계산. 테스트: `ctrl_p_during_a_pending_remote_op_keeps_its_busy_lock`(F7 대기 중 Ctrl-P → 고르기 모드, Esc 로 취소해도 busy 유지, 잠금 중 Enter 무시) |
| 2 | 새 테스트의 clippy `field_reassign_with_default` 경고 | `CompareResult { changed: N, ..Default::default() }` 구조체 리터럴로 교체 |

검증: `cargo test --locked` 261 passed, `cargo fmt --all -- --check` 통과, 3타깃 `cargo check` 경고 0.

## 30. 원격 창도 로컬과 같은 키·같은 열 (2026-12-17)

- **열 배치 통일** — `draw_net_pane` 이 로컬 목록과 같은 2~4열(`app.cols()`, 열 사이 `│`,
  위에서 아래로 채우고 다음 열)로 그리고, 이름·크기·시각을 `entry_line` 과 같은 배치로
  쓴다(`net_row_line`, 기본 날짜 형식은 `app.date_fmt`). `app.hits.net_rows` 에 마지막으로
  그린 한 열 행 수를 남겨 Left/Right(열 이동)·PgUp/PgDn(화면 이동)이 쓴다. `Ctrl-Left/Right`
  는 `set_columns` 로 두 창을 함께 바꾼다.
- **로컬과 같은 키** — 원격 창(`key_net_pane`)에서 `Backspace` 상위, `Enter` 폴더 열기/파일
  보기, `.` 숨김, `Space` 표시, `Ctrl-A` 전체 표시, `t` 경로, `F2`/`Ctrl-V` 보기,
  `F6`/`Ctrl-R` 이름 변경, `F7`/`Ctrl-N`/`Ctrl-K` 폴더 생성, `F8`/`Ctrl-D`/`Del` 삭제,
  `Ctrl-T` 빈 파일 생성, `Ctrl-S` 정렬 순환, `Ctrl-O`/`F10`/`F11`/`F12` 메뉴·NCD·QCD,
  `Ctrl-Q` QCD, `Ctrl-X` 종료, `Alt-R` 다시 읽기, `Alt-N` 로컬로. 확인 창(y/n)과 이름
  입력창은 조합키보다 먼저 처리해 입력 중 오작동을 막는다.
- **서버가 못 하는 명령** — `Ctrl-Z`(압축)·`Ctrl-E`(풀기)·`Ctrl-F`(찾기)·셸 핫키(`F4`~`F9`,
  `Ctrl-F4`~`Ctrl-F9`)는 상태줄에 `… — local list only (Tab to local)` 안내만 띄운다.
- **보기(F2/Ctrl-V)** — `RemoteCmd::ReadFile` → 워커가 `sftp::read_file_preview` 로 읽어
  `RemoteEvent::Read` 로 보낸다(보기 상한 16MB, 폴더는 오류). UI 는 `ViewState::from_bytes` 로
  내부 뷰어를 연다. 읽는 동안 `read_pending` 으로 busy 를 잡고 `compare_owns_busy` 가 이
  잠금도 지킨다.
- **새 파일(Ctrl-T)** — `RemotePrompt::NewFile`, `RemoteCmd::CreateFile` →
  `sftp::create_empty_file`(이미 있으면 오류 — 덮어쓰지 않는다).
- **정렬(Ctrl-S)** — `RemotePaneState.sort`/`desc`. `visible()` 가 폴더 먼저, 그다음
  Name/Ext/Size/Time(기본 Name 오름차순 = 서버 순서).
- **이동(Ctrl-M/Ctrl-W)** — `begin_net_copy(true)`/`begin_net_download(true)` →
  `UploadPlan`/`DownloadPlan` 의 `move_source`·`move_top`. 올리기/내려받기가 확인된
  파일만 원본을 지우고(건너뜀·실패·취소는 남김), 마지막에 빈 폴더만 정리한다
  (`prune_empty_local_dirs`, 원격은 `remove_dir` 실패 무시). 로컬 포커스의 `Ctrl-M`/`Ctrl-W`
  도 네트워크 창이 열려 있으면 서버로 이동한다.
- 테스트: `net_pane_uses_the_same_column_count_as_the_local_list`(2~4열에서 한 줄에 그 수만큼),
  `remote_pane_renames_and_deletes_with_ctrl_keys`, `remote_pane_creates_folder_and_file_with_ctrl_keys`,
  `remote_pane_views_a_file_with_f2`, `remote_pane_sorts_and_moves_by_column`,
  `remote_pane_unsupported_keys_show_a_local_only_notice`, `ctrl_m_moves_files_between_the_panes`,
  `move_upload_deletes_only_the_sources_it_uploaded`,
  `move_download_deletes_only_the_remote_sources_it_downloaded`.

## 31. C21 리뷰 수정 + 같은 장비 접속 거부 (2026-12-17)

| # | 지적 | 수정 |
| --- | --- | --- |
| 1 | 원본과 목적지가 같은 실제 파일이면 이동 후 파일이 사라짐 | 올리기: 파일마다 올리기 전 원본의 정체성(`path_identity` — 유닉스 `(dev, ino)`, Windows 정규 경로)을 잡아 두고, 올린 뒤 원본의 정체성이 바뀌었으면(목적지가 원본 자신을 덮어쓴 것) 삭제하지 않고 `Stats.kept_sources` 에 남긴다. 내려받기: 지우기 전에 `same_local_file(원격 경로를 로컬 경로로 본 것, 로컬 목적지)` 로 같은 실제 파일인지 보고 같으면 지우지 않는다. 요약에 `N source(s) kept (same file as the destination)` + 상세 목록 |
| 2 | 목적지 폴더 생성 실패·취소 후에도 원본의 빈 폴더를 삭제 | 빈 폴더 정리를 **목적지에 같은 폴더가 실제로 있을 때만** 하고(올리기 `prune_local_dirs_after_move` + `remote_dir_exists`, 내려받기 `prune_remote_dirs_after_move` + `local_dir.is_dir()`), **취소했으면 정리 자체를 건너뛴다**(`!cancelled`) |
| 3 | 원격 삭제가 표시한 항목을 무시하고 커서 항목을 삭제 | `RemotePaneState.confirm: Option<Vec<String>>` — `remote_begin_delete` 가 `copy_names()`(표시한 항목 우선, 없으면 커서)를 대상으로 확인 창을 연다. `delete_queue` 로 한 항목씩 차례로 보내고(진행 중 `deleting` 플래그로 잠금 유지, `compare_owns_busy` 에서 제외), 실패는 모아 끝나면 `Deleted N item(s)[, F failed: 이유]` 로 알리고 목록을 다시 읽는다. 확인 줄은 `Delete N items (first, …) … (y/n)` |

- **같은 장비 접속 거부** (사용자 요청) — `src/ssh/local.rs::is_local_host(host, port)`: 루프백 이름(`localhost` 등)·루프백/미지정 주소·이 컴퓨터의 이름·이 컴퓨터의 주소(UDP 소켓으로 출발지 주소가 같은지) 또는 그렇게 풀리는 이름(DNS 는 300ms 제한)이면 true. `remote_flow::local_host_refusal` 이 `server_pick_accept`·`server_auth_accept`·`retry_remote_connect`·`begin_remote_connect` 에서 `Same machine — <name> is this computer (already in the local list, not connected)` 를 띄우고 연결하지 않는다. 테스트 sshd 가 127.0.0.1 에 뜨므로 `App` 에 `#[cfg(test)] allow_local_connect`(기본 true) 훅을 둔다.
- 테스트: `ssh::local` 3개(`loopback_names_and_addresses_are_local`, `this_machines_name_is_local`, `foreign_addresses_and_unknown_names_are_not_local`), `local_server_is_refused_without_connecting`, `remote_pane_deletes_marked_items_not_the_cursor_item`, `move_upload_keeps_a_source_that_is_the_destination`, `move_download_keeps_a_source_that_is_the_destination`, `move_upload_keeps_the_source_folder_when_the_destination_cannot_be_created`, `move_download_keeps_the_remote_folder_when_the_local_destination_cannot_be_created`, `move_upload_cancel_keeps_the_source_folders`, `move_download_cancel_keeps_the_remote_folders`, `move_upload_keeps_a_source_through_a_symlink_alias`, `move_download_keeps_a_source_through_a_symlink_alias`(경로 별칭, unix).

검증: `cargo test --locked` 283 passed, `cargo fmt --all -- --check` 통과, 3타깃 `cargo check` 경고 0.

## 32. C22 리뷰 지적 반영 (2026-12-17)

| # | 지적 | 수정 |
| --- | --- | --- |
| 1 | 다중 삭제 도중 새로고침하면 삭제 중 잠금이 풀림 | `key_net_pane` 에서 `st.deleting` 이면 Tab·비교 취소(Esc) 말고는 모든 원격 명령을 막는다(Alt-R 포함 — 목록 요청을 보내지 않는다). `apply_list` 는 `busy = deleting \|\| refresh_path.is_some() \|\| read_pending.is_some()` 로 계산해 삭제 중 목록 응답이 와도 잠금을 유지한다. 삭제 응답을 `RemoteEvent::Deleted` 로 분리해 `Op`(생성·이름 변경·새 파일)와 섞이지 않게 했다 |
| 2 | 다중 삭제 실패 결과가 사라지고 실패 경로를 알 수 없음 | `delete_current` 로 지금 응답을 기다리는 경로를 기억해 실패를 `"경로: 이유"` 로 남기고, 큐가 끝나면 `delete_report` 에 보관한다. 목록 응답(`apply_list`) 뒤에 `delete_report` 를 꺼내 `Modal::Message("Delete failed")` 창으로 전부 보여 주고, 상태줄에는 `N item(s) could not be deleted` 를 남긴다 |

- 테스트: `multi_delete_blocks_refresh_and_other_remote_commands`(삭제 중 Alt-R·Ctrl-C 무시, `apply_list` 뒤에도 busy 유지, 끝나면 잠금 해제·목록 갱신), `multi_delete_failures_are_reported_after_the_list_refreshes`(읽기 전용 폴더의 파일 삭제 실패 → 목록 갱신 뒤 `Delete failed` 창에 경로·이유, 상태줄 요약, Esc 로 목록 복귀, 파일은 그대로).

검증: `cargo test --locked` 285 passed, `cargo fmt --all -- --check` 통과, 3타깃 `cargo check` 경고 0.

## 33. C23 리뷰 수정 + 삭제 중 전체 입력 잠금 (2026-12-17)

| # | 지적 | 수정 |
| --- | --- | --- |
| 1 | 원격 삭제 중 로컬 창에서 원격 이동을 시작하면 새로 옮긴 파일이 삭제될 수 있음 | `App::remote_deleting()` 을 `handle_key` 맨 앞(작업 검사 뒤)에 두어 **양쪽 창 입력을 모두 막는다** — Tab 전환, 로컬 입력창(Ctrl-R/F6/F7/Ctrl-N 등), 원격 명령 모두. `key_net_pane` 의 deleting 분기(중복)는 제거. 공통 진입점 `begin_net_copy`·`begin_net_download` 도 `block_while_deleting()` 으로 막고 `Remote delete in progress (N left)` 를 상태줄에 알린다 |
| 2 | 삭제 실패 창이 로컬에서 작업 중인 다른 입력 창을 덮어씀 | 실패 보고를 열 때 현재 모달이 `Modal::None` 이면 `open_message`, 아니면 `open_message_over` 로 **덮지 않고 위에 띄워** 닫으면 원래 화면(입력 중이던 내용 포함)으로 돌아가게 했다. C23 의 전체 입력 잠금으로 삭제 중에는 입력 창 자체가 열리지 않는다 |

- 사용자 요청: "삭제중 원격 이동 못하게, 삭제 끝날때까지 입력을 막아줘", "삭제중에는 로컬 입력창이 나올 수 없게 한다 — 인풋을 막으면 된다" → 전체 입력 잠금으로 반영.
- 테스트: `multi_delete_blocks_all_input_including_the_local_pane`(삭제 중 Tab·Ctrl-R·Ctrl-N·F6·F7 무시, 로컬 포커스 가정 상태에서도 로컬 입력창이 열리지 않고 Ctrl-W·`begin_net_copy` 공통 진입점도 막힘, 끝나면 Tab 가능), `delete_failed_report_preserves_an_open_local_input`(열려 있던 이름 변경 입력창을 덮지 않고 위에 띄워 Esc 로 돌아오면 입력 내용 보존).

검증: `cargo test --locked` 287 passed, `cargo fmt --all -- --check` 통과, 3타깃 `cargo check` 경고 0.

## 34. C24 리뷰 수정 (2026-12-17)

| # | 지적 | 수정 |
| --- | --- | --- |
| 1 | 원격 삭제 중에도 마우스와 Ctrl-X 는 전체 입력 차단을 우회 | `App::handle_mouse` 맨 앞에 `remote_deleting()` 검사(명령 표시줄 클릭·기능키 클릭·휠·오른쪽 클릭 모두 무시). 전역 종료 키는 `main.rs::handle_quit_key` 가 `handle_key` 보다 먼저 처리하므로 이 함수에서도 `!self.remote_deleting()` 을 조건으로 걸었다. 키보드 경로(`should_quit`)는 `handle_key` 의 전역 검사로 이미 막혀 있다 |
| 2 | 삭제 실패 창을 마우스 오른쪽으로 닫으면 보관한 입력창이 복원되지 않음 | `cancel_modal` 에 `Modal::Message(_) => self.restore_return_modal()` 추가 — Esc 와 같은 결과(아래 입력창·내용 보존, `return_modal` 소비) |

- 테스트: `multi_delete_blocks_mouse_and_the_global_quit_key`(삭제 중 표시줄 왼쪽 클릭·오른쪽 클릭·휠·`handle_quit_key` 모두 무시, 종료 표시 없음, 끝나면 마우스 클릭과 Ctrl-X 가 다시 동작), `right_click_on_delete_failed_restores_the_open_input`(실패 창을 오른쪽 클릭으로 닫으면 입력창과 텍스트가 복원, `return_modal` 비움).

검증: `cargo test --locked` 289 passed, `cargo fmt --all -- --check` 통과, 3타깃 `cargo check` 경고 0.

## 35. 뷰어는 창 영역에, 서버 창 기능키·Shift-D/Shift-F, nano Ctrl-X 회귀 (2026-12-17)

- **키보드 플래그 리셋(나노 Ctrl-X 깨짐 회귀)** — `main.rs`: 키티 플래그를 쌓거나 풀 때
  한 겹 pop(`CSI <1u`)이 아니라 **스택 전체를 비우는** `CSI <1000u`(`KEYBOARD_RESET`)를
  먼저 보낸다(`reset_keyboard_flags`). 강제 종료(SIGKILL)된 예전 Ndir 가 플래그 스택에 항목을
  남기면 새 실행이 그 위에 push → suspend 의 pop 한 번으로는 남은 플래그가 되살아나 nano 가
  `CSI 120;5u` 를 그대로 받아 `0;5u` 를 찍었다. `apply_keyboard_flags` 는 항상 리셋 후 우리
  것만 push, `pop_keyboard_flags`(suspend·종료·패닉 훅)는 리셋으로 비운다. PTY 하네스로
  스택에 잔존 플래그(11·3)를 심어 두고 F3→자식이 0x18 을 받는 것 확인.
- **F2 뷰어는 그 창 영역에만** — `App.local_view: Option<ViewState>` + `RemotePaneState.view`.
  네트워크 창이 열려 있으면 로컬 F2/Enter(텍스트)는 `local_view`, 서버 F2/Ctrl-V/Enter 는
  `net.view` 에 열고 `ui::draw` 가 각 창 영역에만 `draw_view` 로 그린다(다른 창은 그대로).
  `handle_key` 가 창 뷰어에 먼저 키를 보내고(`key_pane_view`), `Tab` 은 좌우 전환(각 창이 자기
  뷰어 유지), `Esc` 는 그 창 뷰어만 닫는다. 뷰어 키 처리는 `view_key_action` 으로 모달
  뷰어(`key_view`)와 공유. 검색은 `InputKind::ViewSearch { pane: ViewPane }` 로 돌아갈 창을
  기억한다. 네트워크 창이 닫혀 있으면 기존 `Modal::View` 그대로.
- **서버 창 기능키 = 설정된 hotkey** — `net_function_key`/`run_net_hotkey`: F2=보기,
  F1~F9·Shift/Ctrl 조합 = `run_hotkey` 와 같은 규칙(빈 슬롯이면 명령 입력창, `help`=도움말).
  명령이 `%f`/`%F` 를 쓰고 원격 **파일**을 골랐으면 `RemoteCmd::ReadFile` 로 받아 임시 파일
  (`/tmp/ndir-edit-<pid>/<이름>`)로 쓰고 `%f` 를 임시 경로로 확장해 실행 → 명령이 끝나면
  `finish_remote_edit`(main 루프)가 내용 요약값(FNV-1a)을 비교해 바뀌었으면 `spawn_upload`
  (`UploadPlan.overwrite_existing = true` — 충돌 질문 없이 덮어씀)로 되올린다. 바뀌지 않으면
  `No changes: <이름>`. 폴더는 `%f` 에 원격 경로 문자열로 확장해 실행. F3 의 '다음 드라이브'는
  없앴다(사용자 지시: 드라이브 변경은 Shift-D).
- **서버 창 Shift-D** — `Modal::RemoteDrives`(서버 드라이브/볼륨 목록, 현재 드라이브 선택,
  Enter → `remote_list`). **Shift-F** — `Modal::RemoteTreePick`: 옛 `RemoteTree`(지연 로딩
  트리)를 되살려 폴더만 보여 주고 Right 펼침/Left 접기/Enter 그 폴더로 이동, `.` 숨김.
  목록 응답은 `handle_remote_event` 의 `Listed` 에서 요청 번호가 맞을 때만 그 창에 반영.
  `RemotePaneState::next_drive` 는 제거하고 `drive_index`(드라이브 목록 첫 선택)만 남겼다.
- 테스트: `keyboard_flags_are_reset_not_just_popped`, `shift_d_opens_the_server_drive_list`,
  `shift_f_opens_the_server_folder_tree_picker`, `f2_opens_a_viewer_in_its_own_pane_and_tab_switches`,
  `server_pane_hotkey_edits_a_remote_file_and_uploads_the_change`,
  `server_pane_empty_hotkey_prompts_for_a_command`,
  `pane_viewer_draws_only_inside_its_own_pane`(렌더), `remote_pane_finds_the_current_drive_index`.
  기존 `net_pane_creates_and_deletes_a_folder_with_keys` 는 Ctrl-N/Ctrl-D 로 갱신,
  `remote_pane_views_a_file_with_f2` 는 서버 창 뷰어(`net.view`) 확인으로 갱신.

## 36. C26 리뷰 수정 + Alt-P 비교(차이 화면)·원격 커서 이름 (2026-12-17)

- **리뷰 #1 (GUI 편집기 조기 삭제)** — `main.rs::run_pending` 은 원격 편집(`edit_after`) 명령을
  GUI 바로가기로 돌리지 않고 항상 끝날 때까지 기다린다(터미널을 넘기고 suspend 로 실행).
  `finish_remote_edit` 는 바뀐 내용이 없을 때: GUI 명령(`fsutil::is_gui_command`)이면 창이 아직
  열려 있을 수 있으므로 **수정본을 보존**하고 `GUI editor: … not uploaded automatically — edited
  copy kept at <path>` 를 알린다. 터미널 편집기(nano 등)는 끝난 것이 확실하므로 그 편집의
  임시 폴더만 지우고 `No changes` 를 알린다.
- **리뷰 #2 (임시 폴더 공유·실패 수정본 덮임)** — `write_edit_temp` 가 편집마다
  `/tmp/ndir-edit-<pid>-<nanos>/<이름>` 로 **독립된 폴더**를 만든다. 되올리기를 시작할 때
  `EditAfter` 를 `App.edit_upload` 에 보관하고, `TaskMsg::Done` 에서 `finish_edit_upload` 가
  성공(`Upload done: 1 uploaded … 0 failed`)일 때만 그 임시 폴더를 지운다. 실패하면 수정본을
  보존하고 `Upload failed` 창에 경로와 복구 방법(로컬 창에서 Ctrl-C 로 되올리기 등)을 적는다.
- **리뷰 #3 (목록 요청 번호 충돌)** — 요청 번호를 세션 전체 공통 `App.remote_req_id`
  (`next_remote_req_id`)로 바꿨다. `RemotePaneState::begin_list(path, id)` 와
  `remote_tree_pick_list` 이 같은 수열을 쓴다. 트리 창을 Esc 로 닫은 뒤의 일반 목록 요청은
  항상 새 번호이므로 늦게 온 트리 응답이 일반 목록에 섞이지 않는다.
- **원격 창 제목의 커서 이름** — `draw_net_pane` 제목을 `Network <server> — <path>  <cursor>`
  로 바꿔 커서를 옮길 때마다 선택한 파일 이름이 창 윗줄에 보인다(경로가 길면 경로를 줄이고
  이름은 남긴다).
- **파일 비교 = 좌우 분할 차이 화면** — 새 모듈 `src/diff.rs`: 줄 단위 Myers diff(한도
  MAX_D=400, 그 이상은 앞뒤 공통 부분만 남기고 가운데 한 묶음으로) → `DiffRow`(Same/Changed/
  LeftOnly/RightOnly), `hunks`(바뀐 묶음 시작 행). `DiffState`(제목·행·hunks·top·cur_hunk)를
  `Modal::FileDiff` 로 띄우고 `draw_filediff` 가 반으로 나눠 왼쪽(로컬)/오른쪽(원격)에 줄
  번호와 내용을 그리고 바뀐 줄은 빨간 배경(Indexed 52), 지금 묶음은 주황(94), 한쪽에만 있는
  줄은 빗금으로 그린다. `F3` 다음 차이, `F4` 이전 차이(화면 밖이면 스크롤), `Up/Down/PgUp/
  PgDn/Home/End`, `Esc` 닫기. 바이너리 파일은 `Compare` 안내 창에 같음/다름만 보여 준다.
  원격 파일은 `session.read_file` 로 읽어 `RemoteEvent::Read` 에서(`pending_diff`) 로컬 파일과
  함께 차이를 계산한다. 폴더 비교의 1행 `compare_single_file` 은 없앴다.
- **폴더 비교 색 구분** — `draw_compare` 의 상태별 색: `≠` LightYellow, `L` LightGreen,
  `R` LightCyan, `+` Green, `-` Cyan, `!` LightRed — 표시 기호뿐 아니라 이름·크기 칸도 같은
  색으로 칠하고 하단에 기호 설명을 붙인다.
- **Ctrl-P → Alt-P** — 로컬/원격 창 모두 `Alt-P`. 네트워크 창이 열려 있으면 하단 액션 바에
  `Alt-P Compare` 항목(`ActionHit::Compare`, 클릭도 동작)이 나타난다. 네트워크 창이 닫혀 있으면
  Alt-P 가 로컬 비교를 시작한다: 파일이면 같은 폴더의 다른 파일 목록(`Modal::LocalFilePick`,
  `draw_local_file_pick`), 폴더면 폴더 고르기 창(`ChooseDirMode::CompareFolder`, `Compare
  Folder` 제목)에서 고른 두 로컬 폴더를 `compare_trees` 로 비교(`local_compare_folders`,
  업로드 선택 없음).
- 테스트: `remote_edit_keeps_the_copy_for_a_gui_editor`,
  `remote_edit_failure_keeps_the_copy_and_later_edits_use_their_own_folder`,
  `tree_pick_and_pane_list_share_one_request_number_sequence`,
  `file_diff_navigates_between_hunks_with_f3_f4`,
  `alt_p_without_the_network_window_compares_local_files_and_folders`,
  `ui_dialogs::c26_ui_tests` 4개(`action_bar_shows_alt_p_compare_only_with_the_network_window`,
  `net_pane_title_shows_the_cursor_file_name`, `file_diff_draws_both_sides_side_by_side`,
  `folder_compare_uses_distinct_colors_for_size_and_newer`), `diff` 모듈 단위 시험 6개.
  기존 시험들의 Ctrl-P → Alt-P 와 파일 비교 → 차이 화면 기대값 갱신.

## 37. C27 리뷰 수정 — 차이 화면의 정확성 (2026-12-17)

| # | 지적 | 수정 |
| --- | --- | --- |
| 1 | 줄 끝·마지막 개행·잘못된 UTF-8 차이를 "같음"으로 표시 | `diff.rs` 를 **바이트 줄 비교**로 바꿨다. `split_lines` 가 `\n` 을 줄에 포함해 자르고(마지막 줄에 개행이 없으면 그대로 남는다), 비교는 바이트 그대로 한다. 표시는 `display_line` 이 손실 없이 바꾼다 — `\r\n` 은 끝에 `␍`, 개행 없는 마지막 줄은 `∎`, 탭은 4칸, 제어 문자·잘못된 UTF-8 은 `\xNN`. `DiffState::new` 가 `&[u8]` 을 받고 `open_file_diff` 는 `from_utf8_lossy` 를 거치지 않는다(NUL 이 있는 파일만 기존처럼 같음/다름 안내) |
| 2 | 큰 파일에서 같은 줄까지 대량으로 다른 줄로 표시(6000줄 합 초과 시 통째 지움+끼움) | 줄 맞추기를 `MAX_SUM` 컷오프 대신 **공통 앞/뒤 트리밍 + difflib longest-match 분할**(`longest_match`, b 줄 위치 표)로 바꿨다. 줄 수의 합이 아니라 실제 공통 줄 묶음 수만큼만 계산하므로 4000줄 파일의 먼 두 줄 변경도 정확히 두 줄·두 묶음으로 나온다. 연산 예산(`MATCH_BUDGET` 8,000,000)을 넘긴 구간만 `RowKind::Uncertain`(회색, 단정하지 않음)으로 표시하고 `FileDiff.limited` + 아래 `⚠ comparison limited` 안내를 붙인다 |

- 테스트(diff::tests): `trailing_newline_difference_is_a_difference`, `crlf_and_lf_are_different`, `invalid_utf8_bytes_differ_and_are_shown_escaped`, `large_files_with_few_distant_changes_are_exact`(4000줄, 먼 두 줄 → Changed 2, hunk 2), `repeated_lines_in_a_large_file_stay_exact`, `completely_different_files_are_all_changed_and_exact`, `budget_exhaustion_marks_the_region_uncertain`.
- 통합 테스트: `alt_p_remote_diff_keeps_line_endings_and_invalid_utf8` — 실제 sshd 로 Alt-P 원격 비교: `hello\n`↔`hello` → 한 묶음 + `hello∎`, 0x80↔0x81 → `x\x80y`↔`x\x81y`.

## 38. C28 리뷰 수정 — 한도 경고 표시·불확정 행·모호하지 않은 표시 (2026-12-17)

| # | 지적 | 수정 |
| --- | --- | --- |
| 1 | 비교 한도 경고가 안내 뒤에 붙어 잘리고, 불확정 행이 일반 변경과 같은 주황색이며, 불확정 구간의 한쪽만 있는 행이 LeftOnly/RightOnly 로 확정 표시 | `draw_filediff`: `limited` 면 경고를 **제 줄**(본문 아래·하단 안내 위)에 노란색으로 먼저 그리고 본문 높이를 1줄 줄인다. 문구 `⚠ comparison limited — uncertain (?) rows may contain equal lines` 는 80열 안에 들어간다. 불확정 행은 회색 배경(Indexed 238) + 가운데 칸을 `?`(노랑)로, 현재 묶음이면 밝은 회색(Indexed 246, 일반 변경 주황 94 와 구분). `diff.rs`: 예산 초과 구간의 한쪽만 있는 행도 `RowKind::Uncertain` 으로 표시(LeftOnly/RightOnly 단정 안 함) |
| 2 | 서로 다른 바이트가 화면에서 같은 글로 표시(탭 vs 공백 4개, 0x80 vs 글자 `\x80`, CRLF vs 글자 `␍`+LF) | `push_visible`: `\`→`\\`, 탭→`\t`, 제어 문자·잘못된 UTF-8→`\xNN`, 내용 중 실제 `␍`·`∎`→`\u{240d}`·`\u{220e}` — 서로 다른 입력은 항상 다른 글로 보인다 |

- `line_ops(a, b, budget)` 로 예산을 인자로 받게 하고 `FileDiff::build_bytes_with_budget`(비공개)를 추가 — 시험에서 한도 초과 경로를 싸게(예산 2000) 검증.
- 테스트(diff::display_tests): `distinct_bytes_render_as_distinct_text`(탭/공백, 0x80 vs `\x80`, CRLF vs `␍` 글자, `∎` vs 개행 없음), `limited_diff_never_labels_a_one_sided_row_as_certain`(4000/4001줄 A 블록 입력, 예산 2000 → limited, LeftOnly/RightOnly 없음, 짝 없는 Uncertain 존재).
- 테스트(ui_dialogs::c26_ui_tests): `limited_diff_shows_its_warning_and_uncertain_colors_at_80_columns`(80열 렌더에서 `comparison limited` 와 `?` 보임, 불확정 현재 묶음 배경 246·나머지 238, 일반 변경 주황 94·빨강 52 아님).

## 39. Alt-P 로컬 비교 흐름: 항상 NCD 먼저 + 하단 바 상시 표시 (2026-12-17)

- **하단 바**: `Alt-P Compare` 힌트를 네트워크 창 유무와 관계없이 **항상** 오른쪽 힌트 줄에 둔다
  (`ui.rs` hints 고정 목록, `ActionHit::Compare` 클릭도 동작). 80열에서도 보인다.
- **로컬 파일 Alt-P**: 예전에는 같은 폴더의 파일 목록을 바로 열었지만, 이제 **NCD(폴더 고르기)가
  먼저** 열린다. `ChooseDirMode::ComparePickFile { source }` — 제목 `Compare <이름> — pick
  folder`, `Enter open folder`. 폴더를 고르면(`choose_dir_accept`) `open_file_compare_pick` 이
  그 폴더의 파일들(`fsutil::scan_dir` — 파일만, 원래 파일 자신 제외)을 `Modal::LocalFilePick`
  으로 보여 준다(제목 `Compare <이름> with — <폴더>`). 파일을 고르고 `Enter` → `begin_local_file_diff`.
  파일 목록에서 글자를 누르면 그 글자로 시작하는 파일로 커서가 옮겨 간다.
- **로컬 폴더 Alt-P**: 기존처럼 `ChooseDirMode::CompareFolder` 로 NCD 가 열리고 고른 폴더와
  `local_compare_folders` 로 비교한다(변경 없음).
- 테스트: `action_bar_always_shows_alt_p_compare`(창 닫힘/열림/80열 모두 보임),
  `alt_p_without_the_network_window_compares_local_files_and_folders`(갱신 — 파일 → NCD →
  현재 폴더 Enter → 파일 목록 → b.txt → 차이 화면; 폴더 → NCD → dirB → 폴더 비교),
  `alt_p_file_compare_can_pick_a_file_in_another_folder`(NCD 에서 sub 폴더를 열어 그 폴더의
  other.txt 와 비교).

## 40. C30 리뷰 수정 + 파일 고르기 창 크기·위치·정렬 (2026-12-17)

- **C30 리뷰 #1 (숨김 파일을 고를 수 없음)** — `open_file_compare_pick` 이
  `fsutil::scan_dir(folder, true)` 로 숨김 파일까지 담고, `LocalFilePickState.show_hidden`
  (처음엔 `cfg.show_hidden` 을 따름)으로 보일지 정한다. 창에서 `.` 로 뒤집고, 보이는 파일이
  없으면 `(no visible files — press . to show hidden files)` 안내. 숨김 파일만 있는 폴더에서도
  고를 수 있다.
- **C30 리뷰 #2 (70열 미만에서 `Alt-P Compare` 사라짐)** — `ui.rs::action_hints_fitting`:
  첫 힌트(`Alt-P Compare`)를 우선으로, 왼쪽 액션 목록 몫(`MIN_ACTION_W = 16`)을 남긴 채
  들어가는 힌트만 그린다. 아주 좁은 화면에서도 `Alt-P Compare` 와 클릭 영역이 남는다.
- **파일 고르기 창 크기·위치** — `draw_local_file_pick` 이 `side_popup_rect` 로 화면 한쪽에
  세로로 크게(폭 45%, 높이는 화면 − 2줄) 띄운다. **원본 파일이 왼쪽 절반이면 오른쪽, 오른쪽
  절반이면 왼쪽**(`App::cursor_in_left_half()` — 열 번호로 판단, 2열은 첫 열, 3열은 첫 열만,
  4열은 앞 두 열). 목록은 이름·크기 두 칸, 선택 행 강조, 숨김 파일은 흐린 색, 안내 줄에
  `N/M  Up/Down Enter compare  . hidden  Esc cancel`.
- **이름 순 정렬 + 첫 글자 점프** — `open_file_compare_pick` 이 이름(소문자) 순으로 정렬.
  `LocalFilePickState::jump_letter` 는 같은 글자를 또 누르면 다음 파일로 넘어간다(대소문자 무시,
  순환). PageUp/PageDown 은 `page`(그린 본문 높이)만큼, Home/End 는 처음/끝.
- 테스트: `ui::tests::alt_p_compare_hint_survives_narrow_terminals`(69·60·50·40·30·20·16열에서
  힌트 텍스트·69열 클릭 영역), `ui_dialogs::c26_ui_tests::
  file_pick_window_opens_on_the_opposite_side_and_is_tall`(좌→우/우→좌, 제목 줄 위쪽·안내 줄
  아래쪽, 60열에서 이름·크기 보임), `app::tests::cursor_in_left_half_follows_the_column`
  (2/3/4열), `ssh::flow_tests::file_pick_lists_in_name_order_and_jumps_by_letter`(정렬·m/a
  점프·같은 글자 다음 파일·대소문자·`.` 토글·숨김 설정 반영),
  `file_pick_can_show_hidden_files_in_a_hidden_only_folder`(숨김 파일만 있는 폴더에서 `.` 로
  보이게 해 비교).

## 41. C31 리뷰 수정 — 고르기 창 자리·크기와 글자 점프 초기화 (2026-12-17)

| # | 지적 | 수정 |
| --- | --- | --- |
| 1 | 좁은 화면에서 파일 선택 창이 원본 파일이 있는 열을 가림(최소 44열 강제) | `ui_dialogs::source_cell_rect` 로 **원본 칸의 실제 화면 영역**(`hits.list`·`col_w`·`cols`·`rows`·`sel` 로 `draw_list` 와 같은 열 계산)을 구하고, `pick_popup_rect` 가 그 칸을 **벗어난 쪽**(원본이 왼쪽 절반이면 화면 가운데 또는 원본 칸 오른쪽 끝 중 더 먼 곳에서 오른쪽 끝까지, 아니면 원본 칸 왼쪽 끝 안에서 왼쪽 끝까지)에 자리를 잡는다. 원하는 폭(화면 45%, 최소 24)은 남는 폭에 맞춰 줄이고(`MIN_PICK_W = 20` 보다 좁으면 더 넓은 쪽을 고름), 양쪽 다 없으면 기존 가운데 팝업으로 물러난다. 60·80열 × 2열에서 원본 칸과 창이 가로로 겹치지 않음을 렌더 시험으로 확인 |
| 2 | 커서 이동 뒤 같은 첫 글자를 누르면 이전 점프 위치 기준으로 이동 | `LocalFilePickState::move_sel`·`clamp_sel`·`toggle_hidden` 이 `last_jump = None`, Home/End/PageUp/PageDown 은 새 `set_sel` 로 선택을 옮기며 초기화(메인 목록과 같은 규칙). `draw_local_file_pick` 은 그리면서 `last_jump` 를 지우지 않게 범위만 직접 자른다 |

- 테스트: `file_pick_window_opens_on_the_opposite_side_and_is_tall`(120열 좌/우, 60·80열 × 왼/오른 열에서 `pick_popup_rect` 와 `source_cell_rect` 가 겹치지 않음, 파일 이름·크기 보임), `file_pick_lists_in_name_order_and_jumps_by_letter`(방향키로 이동한 뒤 `a` 를 누르면 예전 점프 다음이 아니라 지금 위치부터 찾아 alpha.txt 로 감).

## 42. 폴더 비교 — Beyond Compare 식 좌우 두 칸 + 색 구분 (2026-12-18)

- `draw_compare` 를 다시 짰다. 머리줄 `LOCAL | REMOTE`(각 칸에 `SIZE`, `MODIFIED` 열 이름)에
  이어 본문은 같은 줄에 왼쪽 로컬 항목과 오른쪽 원격 항목을 나란히 둔다(`compare_side_line`,
  `compare_side_header`, `compare_cols`). 칸 폭이 좁으면 수정 시각 → 크기 칸을 차례로 뺀다.
- 색(`folder_compare_color`):
  - 수정 시각이 더 나중인(변경된) 쪽 = **LightRed** (`L` 로컬 새로움, `R` 원격 새로움). 반대쪽은
    흐린 회색. 크기만 다르면(`≠` 양쪽) 날짜를 견줘 늦은 쪽이 붉고, 날짜도 같으면 양쪽 붉게.
  - 한쪽에만 새로 생긴 항목 = **LightBlue** (`+` 로컬만, `-` 원격만).
  - 파일↔폴더 종류 다름 = LightMagenta (`!` 양쪽).
  - 같은 항목 = DarkGray(표시 없음).
  - 상태 기호는 그 상태의 주인인 쪽에만 찍는다(`compare_side_mark`) — `CompareState::mark` 제거.
- `F3` 다음 차이 줄, `F4` 이전 차이 줄(같은 항목 건너뜀, 끝에서 멈춤 — `next_compare_diff`),
  제목에 `F3/F4 next/prev diff` 안내.
- 하단 요약: `N changed, N same, N remote only   row i/N   red=newer  blue=added  L local newer
  R remote newer  ≠ size  ! type`.
- 테스트: `folder_compare_draws_two_panes_with_red_newer_and_blue_added`(머리줄 LOCAL/REMOTE,
  좌우 이름 같은 줄, 로컬/원격 새로움 각각 붉은 쪽과 회색 쪽, 크기 다름 날짜 판정, 로컬만/원격만
  푸르게, 같은 항목 회색, 기호 L/R/+/−/≠), `folder_compare_f3_f4_jump_between_changed_rows`.

## 43. 폴더 비교 — 트리 접기/펼치기, 숨김 토글, 폴더 색, Enter 로 파일 보기 (2026-12-18)

- **CompareState 확장** (`remote_ui.rs`): `hidden`(기본 false — `.` 로 토글), `expanded: HashSet<String>`
  (기본 빈 집합 — 모든 폴더 접힘), `left_root: Option<PathBuf>`(파일 보기용 왼쪽 기준),
  `right_local: Option<PathBuf>`(로컬끼리 비교의 오른쪽 기준). `CompareState::new(result, title)`
  로 기본값 생성, `visible_rows()` 가 부모-자식(경로의 마지막 `/` 앞)으로 묶어 폴더 먼저·이름
  소문자 순 트리 순서로 보이는 줄(`CompareVisibleRow{row, depth, has_children, expanded}`)을
  돌려준다(숨김은 경로의 어느 조각이든 `.` 으로 시작하면 감추고, 접힌 폴더의 자식은 감춘다).
  `folder_has_changes(rel)` 는 `rel/` 로 시작하는 줄에 Same 이 아닌 것이 있는지 본다.
- **그리기** (`ui_dialogs.rs::draw_compare`, `compare_side_line`): 보이는 줄 기준으로 그리고 이름
  앞에 `depth` 만큼 들여쓰기 + `▸`/`▾` 화살표. 색(`folder_compare_color(row, side, folder_changes)`):
  폴더는 변경 없음 `Color::Red`(어두운 빨강), 내용 변경 있음 `Color::LightRed`(밝은 빨강),
  한쪽만 `LightBlue`; 파일은 기존 규칙(새로움 붉게, 추가 푸름, 종류 다름 자홍, 같음 회색).
- **키** (`input.rs::key_compare`): `.` 숨김 토글, `Enter` 폴더 펼침/접힘·파일 보기, `Left` 접기
  또는 부모로, `Right` 펼치기, `Up/Down/PgUp/PgDn/Home/End` 는 보이는 줄 기준,
  `F3/F4` 는 보이는 줄에서 다음/이전 차이(폴더는 내용 변경이 있으면 차이로 봄 —
  `next_compare_diff`).
- **파일 보기** (`remote_flow.rs::compare_open_selected`): 왼쪽 로컬 사본 → 오른쪽 로컬(로컬끼리
  비교) → 원격 사본(세션 `read_file`, `pending_compare_view` → `RemoteEvent::Read` 에서 뷰어)
  순으로 연다. 뷰어를 닫으면 `App.view_back_compare` 로 비교 화면을 되살린다(`key_view` 의
  Close 에서 복원).
- 테스트: `ssh::flow_tests::folder_compare_toggles_hidden_folds_folders_and_views_a_file`(기본
  숨김 감춤·폴더 접힘, `.` 토글, Enter 접기/펼치기, Right 펼침, 파일 Enter → View(로컬 내용),
  Esc → 비교 복귀(펼침 유지), Esc → 닫기), `folder_compare_colours_folders_dark_red_updated_red_added_blue`(▸
  화살표·자식 감춤·폴더 색 Red/LightRed/LightBlue).

## 44. 폴더 비교 — Enter 는 파일 비교, 화면 밖으로 나갈 때만 스크롤, 로컬끼리 비교 머리줄 경로 (2026-12-18)

- **Enter = 파일 비교**: `compare_open_selected` → `compare_open_selected_diff` (`remote_flow.rs`).
  로컬끼리 비교는 양쪽 로컬 파일을 읽어 `open_file_diff`, 원격 비교는 로컬 사본을 먼저 읽고
  `PendingCompareDiff{back, left_name, left_bytes, right_name}` 을 두고 `session.read_file` →
  `RemoteEvent::Read` 에서 `open_file_diff`. 한쪽에만 있는 파일은 없는 쪽을 `(missing)`·빈 내용으로
  견준다. 닫으면 `App.compare_back` 을 `key_filediff`(Esc/q) → `Modal::Compare` 로 복원하고
  `restore_return_modal` 도 복원한다(파일 비교가 이진 파일 메시지를 띄운 경우까지).
  `view_back_compare`/`pending_compare_view` 는 제거하고 `compare_back`/`pending_compare_diff` 로 통합.
- **스크롤**: `CompareState.top`·`page` 추가. 그릴 때 `page = body_h`, `top` 은 `adjust_offset`
  으로 커서가 보이게만 조정. 키는 `move_sel`/`set_sel`(PageUp/Down 은 `page` 만큼)로 움직이며
  화면 안 이동은 `top` 을 그대로 둔다 — 맨 아래에서 내려가면 스크롤, 위로는 맨 위 줄까지
  커서 이동, 그 위로 가면 위로 스크롤.
- **머리줄**: `left_root`·`right_local` 이 둘 다 있으면(로컬끼리 비교) `LOCAL`/`REMOTE` 대신 두
  폴더의 전체 경로(`display()`). `fit_path_tail` 로 칸 폭에 맞춰 끝(폴더 이름)을 남기고 앞을 `…`.
- 테스트: `local_folder_compare_header_shows_full_paths`,
  `folder_compare_scrolls_only_when_the_cursor_leaves_the_view`,
  `folder_compare_toggles_hidden_folds_folders_and_views_a_file`(Enter → `Modal::FileDiff` 의 양쪽 내용,
  Esc → 비교 복귀).

## 45. 파일 비교 — 커서 막대·폴더 비교와 같은 스크롤·하단 두 줄에 긴 줄 표시 (2026-12-18)

- `diff::DiffState`: `sel: usize` 추가, `clamp_top`·`scroll`·`goto` 를 `adjust_top_for(page)`·
  `set_sel(sel, page)`·`move_sel(delta, page)` 로 바꿈(화면 안이면 `top` 유지, 화면 밖으로
  나갈 때만 민다 — 폴더 비교 `CompareState` 와 같은 규칙). `jump_hunk` 는 커서를 묶음 첫 줄로.
- `input::key_filediff`: Up/Down/PageUp/PageDown/Home/End 가 커서를 옮긴다(`hits.diff_h` 가 화면).
- `ui_dialogs::draw_filediff`: `&mut DiffState` 로 받아 `top` 을 맞추고, 커서 줄에 `sel_style`
  막대(가운데 구분선 포함). 맨 아래 두 줄(`detail_h = 2`, inner 높이 >= 5)에 `◀ <왼쪽>`·
  `▶ <오른쪽>` 로 커서 줄의 문자열을 창 전체 폭으로 표시. 그 위에 요약 줄, (한도 경고).
  요약은 `hunk i/n  row i/total`.
- `diff_side_spans` 에 `selected`·`sel` 인자 추가(선택 줄은 테마 선택 배경).
- 테스트: `file_compare_shows_the_cursor_bar_and_both_lines_at_the_bottom`,
  `file_compare_scrolls_only_when_the_cursor_leaves_the_view`.

## 46. 파일 비교 — 커서 막대 왼쪽/오른쪽 색 구분, 하단 두 줄도 같은 색 (2026-12-18)

- `DIFF_CURSOR_LEFT_BG = Indexed(25)`(파랑), `DIFF_CURSOR_RIGHT_BG = Indexed(91)`(자주).
  `diff_side_spans` 의 `sel: Style` 인자를 `cursor_bg: Color` 로 바꿔 왼쪽/오른쪽 칸이 각자의
  막대 색을 쓰게 했다(굵게, 흰 글자). 선택 줄의 가운데 구분선은 왼쪽 막대 색.
- `draw_filediff` 의 하단 두 줄(`◀ 왼쪽` / `▶ 오른쪽`)도 같은 `left_cursor`/`right_cursor`
  스타일로 채워 커서 막대와 색을 맞춘다.
- 테스트: `file_compare_shows_the_cursor_bar_and_both_lines_at_the_bottom` — 왼쪽 Indexed(25),
  오른쪽 Indexed(91), 하단 `◀`/`▶` 줄의 배경이 각각 같은 색, 커서가 아닌 줄은 아니다.

## 47. 비교 화면 화살표 복사 — 폴더 비교는 파일 단위(즉시 확인 저장), 파일 비교는 줄 복사(닫을 때 저장) (2026-12-18)

- **가운데 화살표 칸**(3칸: `→` `←` `│`)을 폴더 비교·파일 비교 모두에 넣었다. 바뀐 줄에서
  왼쪽에 항목/줄이 있으면 `→`(오른쪽으로 복사), 오른쪽에 있으면 `←`(왼쪽으로 복사). 같은 줄엔
  화살표 없음.
- **폴더 비교** (`key_compare`, `remote_flow::compare_copy_selected`/`start_compare_copy`):
  파일 줄에서 `Right` = `→`, `Left` = `←`; `Alt+Right`/`Alt+Left` 는 폴더 줄 포함(폴더는 아래
  전체를 통째로). 누르면 `Modal::Confirm`(`ConfirmAction::CompareCopy`, 제목 "Copy",
  `Copy → <항목> to <대상>?`)를 띄우고 y/Enter 로 그때 복사한다(예/아니오).
  - 로컬끼리: `std::fs::copy`·재귀 복사(`copy_file_local`/`copy_tree_local`) 후
    `local_compare_folders` 로 다시 비교하며 `CompareUiState{hidden, expanded, sel, top}` 를
    `apply_ui_state` 로 되살린다.
  - 원격: `→` 는 `upload_plan_for_rel` 로 그 항목(폴더면 전체)만 담은 `UploadPlan
    {overwrite_existing:true}` → `spawn_upload`; `←` 는 상위 폴더 기준 `spawn_download`.
    작업이 끝나면(`compare_after_task` → `pending_task` Done) `begin_compare_folders` 로 다시
    비교하고 `compare_ui_restore` 를 다음 비교 결과에 적용한다.
  - 화면 제목에 `→/←: copy` 키 안내, 하단 줄에 `→/← copy (file)  Alt+→/← copy (folder)`.
- **파일 비교** (`DiffState` 확장: `left_lines`/`right_lines` 문서, `orig_left`/`orig_right`,
  `left_target`/`right_target: Option<DiffSideTarget>`):
  - `copy_row(to_right, page)`: 커서 줄의 반대쪽 줄을 복사한다(바뀐 줄만). 한쪽에만 있는 줄은
    반대쪽에 끼워 넣는다(`insert_index`). 복사 뒤 `rebuild_diff` 로 차이를 다시 계산한다.
    `left_changed`/`right_changed`/`changed` 로 고쳤는지 판단.
  - `key_filediff`: `Right` = `copy_row(true)`, `Left` = `copy_row(false)`.
  - `Esc`/`q` — 고친 것이 있으면 `begin_diff_save` → `Modal::Confirm`(`ConfirmAction::DiffSave
    { side }`, 제목 "Save", `Save changes to <name>?`)로 **왼쪽 → 오른쪽 순서로 따로** 묻는다
    (`ask_next_diff_save`/`diff_save_answer` — y 는 `confirm_accept`, n 은 `key_confirm` 에서
    처리). 다 물으면 `finish_diff_save` 가 저장하기로 한 쪽을 쓴다 — 로컬은 `std::fs::write`,
    원격(`DiffSideTarget::Remote{dir,name}`)은 임시 파일로 써서 `spawn_upload
    {overwrite_existing:true}`. 닫으면 `compare_back` 으로 폴더 비교 복귀(없으면 Modal::None).
  - 저장 대상은 폴더 비교 Enter(`compare_open_selected_diff`: 로컬끼리는 양쪽 `Local`, 원격은
    로컬 `Local` + `Remote`, 한쪽만 있는 파일은 없는 쪽 `None`), Alt-P 파일 비교
    (`PendingDiff.remote_path` → `Local` + `Remote`), 로컬 파일 비교(`begin_local_file_diff`
    → 양쪽 `Local`)에서 붙인다. `open_file_diff_targets` 추가.
  - 하단 요약에 `[modified — Esc asks to save]`, `→ copy right  ← copy left` 안내.
- 테스트: `diff::tests::copy_row_edits_the_other_side_and_rebuilds_the_diff`,
  `folder_compare_arrow_copies_a_file_both_directions_after_confirm`,
  `file_compare_copies_lines_and_asks_to_save_on_esc`,
  `file_compare_asks_both_sides_in_order_when_both_changed`, 렌더 화살표 검증(폴더 비교·파일 비교).

## 48. 비교 화면 가운데 3칸 띠(→ =/≠ ←), 마우스 클릭 복사, 폴더 비교 Space 선택, 확인창은 비교 창 위에 (2026-12-18)

- **가운데 3칸 띠** (`ui_dialogs::compare_separator_spans`, `CMP_SEP_W = 7`):
  `│ → │ =·≠ │ ← │` — 왼쪽 칸 `→`(오른쪽으로 복사), 가운데 `=`/`≠`(불확정은 `?`), 오른쪽 칸
  `←`(왼쪽으로 복사). 폴더 비교·파일 비교 모두 `body_w = width - 7`, `left_w = body_w/2`,
  `right_w = body_w - left_w`, 머리줄도 같은 띠(화살표는 회색, 가운데 빈칸).
  - 파일 비교: 화살표는 다른 줄(`kind.is_diff()`)에만 — 왼쪽 줄이 있으면 `→`, 오른쪽 줄이 있으면
    `←`. 같은 줄은 `=` 이고 화살표 없음.
  - 폴더 비교: 화살표는 바뀐 줄(`state != Same` 또는 폴더 내용 변경) 또는 **Space 로 표시한 줄**
    (`CompareState.marked`)에만. 같은 줄은 표시하면 화살표가 뜨고 `*` 표시(메인 목록과 같이
    `theme.marked` 색 + 굵게).
- **마우스 클릭** (`Hits.copy_arrows: Vec<(Rect, CopyArrowHit{row, to_right})>`, 그릴 때 채우고
  `sep_arrow_rect` 로 칸 영역): `input::handle_mouse` 의 모달 처리에서 `Modal::Compare`/
  `Modal::FileDiff` 일 때 좌클릭이 화살표 칸이면 `click_copy_arrow` — 그 줄로 커서를 옮기고
  `compare_copy_selected`(폴더 비교) 또는 `DiffState::copy_row`(파일 비교)를 실행.
- **폴더 비교 Space 선택** (`CompareState.marked: HashSet<String>`, `CompareUiState.marked` 에 포함):
  `key_compare` 의 `Space` 가 파일 줄의 rel 을 토글. 표시한 줄은 같은 파일이어도 복사 가능
  (`can_copy = state != Same || folder_has_changes || marked`). 표시 없는 같은 줄에서
  Left/Right 를 누르면 `Same file — press Space to select it, then copy` 안내만 하고 복사하지 않는다.
- **확인창은 비교 화면 위에**: `draw_modal` 의 `Modal::Confirm` 가지에서 `app.return_modal` 이
  `Modal::Compare` 면 먼저 `draw_compare` 로 비교 화면을 그리고 그 위에 `draw_confirm` 을 그린다
  (폴더 비교창이 닫히지 않는다). `pending_diff_save` 가 있으면 `draw_filediff` 도 뒤에 그린다
  (파일 비교 저장 확인창도 차이 화면 위에).
- 테스트: `compare_copy_confirm_is_drawn_over_the_folder_compare`,
  `compare_copy_arrows_are_clickable_with_the_mouse`, `diff_save_confirm_is_drawn_over_the_file_compare`,
  기존 렌더 테스트에 `│→│≠│←│` / `│ │=│ │` 검증 추가.

## 49. C43 리뷰 수정 + 다른 파일에만 화살표·≠, 상위 폴더로 나오면 커서 유지 (2026-12-19)

- **화살표·`≠` 는 실제로 다른 항목에만**: `CompareState::is_different()`(LocalOnly | RemoteOnly |
  SizeDiffers | TypeDiffers) 추가. 폴더 비교의 `differs`·`folder_has_changes`·`can_copy` 가
  `state != Same` 대신 `is_different()` 를 쓴다 — 수정 시각만 다른 Newer(L/R)는 붉은색으로만
  보여 주고 가운데 `=`·화살표 없음(같은 파일로 취급, Space 로 표시하면 복사 가능).
- **[P1] 로컬 폴더 비교 `←` 확인창 목적지**: `compare_copy_selected` 의 `(Left, Some(_))` 목적지를
  `left_root` 로 고침(전에는 오른쪽 폴더를 표시). 확인 문구와 실제 복사 대상이 같은 폴더.
- **[P2] 저장 확인창 오른쪽 클릭**: `cancel_modal` 의 `Modal::Confirm` 에서 `ConfirmAction::DiffSave
  { side }` 는 `diff_save_answer(side, false)` 로 "아니오" 와 같게 처리(다음 쪽을 묻거나 닫는다 —
  수정한 비교 상태를 잃지 않는다). `CompareCopy` 는 `compare_copy` 를 비우고 `return_modal` 복원.
- **상위 폴더로 나오면 커서 유지**: `App::chdir`·`go_prev` 뒤 `select_leaving_child` 가 방금 나온
  하위 폴더 이름에 커서를 둔다. 원격 창도 `RemotePaneState::apply_list` 에서 경로가 하위 폴더의
  부모로 바뀌면 그 폴더 이름을 선택한다.
- 테스트: `going_back_to_the_parent_puts_the_cursor_on_the_folder_we_left`,
  `remote_pane_puts_the_cursor_on_the_folder_we_left_when_going_up`,
  `right_click_on_save_confirm_answers_no_and_keeps_the_edited_diff_flow`,
  `folder_compare_arrow_copies_a_file_both_directions_after_confirm`(← 목적지 확인),
  `compare_copy_arrows_are_clickable_with_the_mouse`(← 클릭 목적지), 폴더 비교 렌더 테스트 갱신.

## 50. 폴더 비교 좌우 포커스 — 포커스 쪽 밝게, 반대쪽 커서는 어두운 빨강 (2026-12-21)

- `CompareState.focus_right: bool`(기본 false = 왼쪽/로컬 포커스) 추가, `CompareUiState.focus_right`
  로 다시 비교해도 유지(`ui_state`/`apply_ui_state`). `input::key_compare` 의 `Tab`/`BackTab` 이
  좌우 포커스를 뒤집는다.
- `ui_dialogs::compare_cursor_style(app, focused)` — 포커스 쪽은 `sel_style(app)`(현재 선택 색,
  밝게), 포커스 없는 쪽은 `CMP_CURSOR_DIM_BG = Color::Indexed(52)`(어두운 빨강) + 회색 글자.
- `compare_side_line` 에 `focused` 인자 추가: 선택 줄 스타일을 `compare_cursor_style(app, focused)`
  로. `compare_side_header` 도 `focused` 인자 — 포커스 쪽 머리줄 흰색, 반대쪽 회색.
- `compare_separator_spans` 가 왼쪽/오른쪽 세로선·화살표 스타일을 따로 받는다: 가운데 띠의 왼쪽
  절반(`│ → │`)은 왼쪽 칸 커서 스타일, 오른쪽 절반(`│ ← │`)은 오른쪽 칸 커서 스타일, 가운데
  `=`/`≠` 는 선택 줄에서 밝은 선택 색. 파일 비교 호출은 양쪽 같은 `bar_style`(변경 없음).
- 제목 키 안내에 `Tab: side`, 하단 줄에 `Tab focus side`.
- 테스트: `folder_compare_focus_brightens_one_side_and_dims_the_other_to_dark_red`(기본 왼쪽
  밝음/오른쪽 Indexed(52), Tab 뒤 반대, 머리줄 White/Gray, `ui_state().focus_right`).

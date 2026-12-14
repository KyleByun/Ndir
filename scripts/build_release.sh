#!/bin/sh
# 릴리스 바이너리를 만든다: 네이티브(release) + musl + windows-gnu → bin/.
#
# 버전 규칙의 마지막 자리(패치)는 빌드마다 1 오르지만, **한 번에 여러 타깃을 빌드하면
# 모두 같은 번호**를 가져야 한다. 그래서 이 스크립트가 `VERSION` 을 한 번만 갱신하고
# NDIR_BUILD_NUM/NDIR_BUILD_EPOCH 로 고정해 모든 타깃에 같은 값을 넘긴다.
# `VERSION` 은 git 에 커밋되므로 다른 OS 에서 빌드해도 같은 번호를 이어 받는다.
set -eu

root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"
mkdir -p bin

# 번호는 **원격 최신보다 높아야** 한다. 다른 OS/클론이 먼저 릴리스했는데 그 커밋을 아직
# 받지 않았다면 로컬 VERSION 만 올려 같은 번호를 다시 발급하게 되므로, 원격을 먼저 본다.
sync_remote_version() {
  remote="${1:-origin}"
  branch=$(git rev-parse --abbrev-ref HEAD)
  # 원격을 조용히 확인한다(네트워크가 없으면 그냥 넘어간다 — 오프라인 빌드는 막지 않는다).
  if ! git fetch --quiet "$remote" "$branch" 2>/dev/null; then
    printf 'note: could not reach %s — using the local VERSION\n' "$remote" >&2
    return 0
  fi
  remote_version=$(git show "FETCH_HEAD:VERSION" 2>/dev/null | tr -d ' \n' || true)
  local_version=$(./scripts/bump_version.sh show)
  [ -n "$remote_version" ] || return 0
  if [ "$remote_version" = "$local_version" ]; then
    return 0
  fi
  # 원격이 더 높으면 그 값을 기준으로 삼는다(이미 발급된 번호를 다시 쓰지 않는다).
  if ./scripts/version_gt.sh "$remote_version" "$local_version"; then
    printf 'remote is ahead (%s > %s) — taking the remote number\n' \
      "$remote_version" "$local_version" >&2
    ./scripts/bump_version.sh set "$remote_version" >/dev/null
  fi
}

sync_remote_version "${NDIR_REMOTE:-origin}"

# 패치 번호를 한 번만 올린다(VERSION 파일이 단일 기준).
./scripts/bump_version.sh patch >/dev/null
version=$(./scripts/bump_version.sh show)
num=$(echo "$version" | cut -d. -f3)
epoch=$(date +%s)
export NDIR_BUILD_NUM="$num"
export NDIR_BUILD_EPOCH="$epoch"
printf 'version: %s (all targets)\n' "$version"

# cargo 실패를 삼키지 않는다 — `| tail` 은 종료 코드를 tail 것으로 바꾸므로 쓰지 않는다.
build() {
  name="$1"
  shift
  # build.rs 를 건드려 빌드 스크립트를 다시 실행시킨다(고정된 번호를 다시 읽는다).
  touch build.rs
  printf 'building %s\n' "$name"
  log="target/build-$name.log"
  if ! cargo build --release "$@" > "$log" 2>&1; then
    printf 'build failed: %s\n' "$name" >&2
    tail -20 "$log" >&2
    exit 1
  fi
  tail -1 "$log"
}

build "native"
build "linux-musl" --target x86_64-unknown-linux-musl
build "windows-gnu" --target x86_64-pc-windows-gnu

# 세 바이너리가 모두 만들어졌을 때만 복사한다(오래된 파일을 새 릴리스처럼 내보내지 않는다).
for bin in \
  "target/x86_64-unknown-linux-musl/release/ndir" \
  "target/x86_64-pc-windows-gnu/release/ndir.exe"
do
  [ -f "$bin" ] || { printf 'missing artifact: %s\n' "$bin" >&2; exit 1; }
done
cp target/x86_64-unknown-linux-musl/release/ndir bin/ndir-linux-x86_64
cp target/x86_64-pc-windows-gnu/release/ndir.exe bin/ndir-windows-x86_64.exe

printf '\nversion  %s\n' "$version"
printf 'native   %s\n' "$(./target/release/ndir --version)"
printf 'linux    %s\n' "$(./bin/ndir-linux-x86_64 --version)"
# Windows 실행 파일은 UTF-16LE 문자열이라 strings 로 버전을 못 읽는다 — 고정 값으로 알린다.
printf 'windows  ndir %s (pinned, %s bytes)\n' \
  "$version" \
  "$(wc -c < bin/ndir-windows-x86_64.exe | tr -d ' ')"

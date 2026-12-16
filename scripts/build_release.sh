#!/bin/sh
# 릴리스 바이너리를 만든다: 네이티브(release) + musl + windows-gnu → bin/.
#
# 버전 규칙의 마지막 자리(패치)는 빌드마다 1 오른다. `scripts/bump_version.sh patch` 가
# VERSION·Cargo.toml·Cargo.lock 을 함께 갱신하고, 그 번호를 NDIR_BUILD_NUM/NDIR_BUILD_EPOCH
# 로 고정해 **모든 타깃이 같은 번호**로 빌드되게 한다.
set -eu

root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"
mkdir -p bin

# 패치 번호를 한 번만 올린다(VERSION 파일이 단일 기준).
./scripts/bump_version.sh patch >/dev/null
version=$(./scripts/bump_version.sh show)
num=$(echo "$version" | cut -d. -f3)
epoch=$(date +%s)
export NDIR_BUILD_NUM="$num"
export NDIR_BUILD_EPOCH="$epoch"
# russh(ring) 은 C 코드를 cc-rs 로 빌드한다 — musl 타깃에도 C 컴파일러가 필요하므로
# 호스트 cc 를 지정한다(정적 링크는 링커가 musl 타깃으로 처리).
export CC_x86_64_unknown_linux_musl="${CC_x86_64_unknown_linux_musl:-cc}"
export AR_x86_64_unknown_linux_musl="${AR_x86_64_unknown_linux_musl:-ar}"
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

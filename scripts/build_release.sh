#!/bin/sh
# 릴리스 바이너리를 만든다: 네이티브(release) + musl + windows-gnu → bin/.
#
# 버전 규칙의 마지막 자리(패치)는 **새로 컴파일될 때마다** build.rs 가 올린다.
# 그래서 이 스크립트는 타깃마다 build.rs 를 건드려 강제로 다시 돌린다 —
# 같은 소스로 `cargo build` 를 다시 실행하면 캐시가 재사용되어 새 빌드가 아니므로
# 패치 번호도 그대로인 것이 정상이다.
set -eu

root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"
mkdir -p bin

build() {
  # build.rs 를 건드려 빌드 스크립트를 다시 실행시킨다(패치 번호 +1).
  touch build.rs
  printf 'building %s\n' "$1"
  shift
  cargo build --release "$@" 2>&1 | tail -1
}

build "native"
build "linux-musl" --target x86_64-unknown-linux-musl
build "windows-gnu" --target x86_64-pc-windows-gnu

cp target/x86_64-unknown-linux-musl/release/ndir bin/ndir-linux-x86_64
cp target/x86_64-pc-windows-gnu/release/ndir.exe bin/ndir-windows-x86_64.exe

printf '\nnative   %s\n' "$(./target/release/ndir --version)"
printf 'linux    %s\n' "$(./bin/ndir-linux-x86_64 --version)"
# Windows 실행 파일은 UTF-16LE 문자열이라 strings 로 버전을 못 읽는다 —
# 마지막 빌드가 받은 패치 번호(.buildnum)로 대신 알린다.
printf 'windows  %s.%s (last build, %s bytes)\n' \
  "$(./scripts/bump_version.sh show | cut -d. -f1-2)" \
  "$(cat .buildnum | tr -d '\n')" \
  "$(wc -c < bin/ndir-windows-x86_64.exe | tr -d ' ')"

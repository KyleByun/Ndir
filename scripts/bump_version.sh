#!/bin/sh
# 버전 자리 하나를 올린다. 버전은 `VERSION` 파일 하나에 있고(git 커밋 대상),
# 모든 OS 빌드가 이 값을 함께 쓴다.
#
#   bump_version.sh major   # 첫 자리 — 손으로 정할 때만
#   bump_version.sh minor   # 가운데 자리 — GitHub 에 push 할 때 (patch 는 0 으로)
#   bump_version.sh patch   # 마지막 자리 — 새로 빌드될 때마다 (build.rs 가 자동으로 올린다)
#   bump_version.sh set X.Y.Z  # 값을 그대로 지정
#   bump_version.sh show    # 지금 버전만 보여 준다
#
# `VERSION` 과 `Cargo.toml`/`Cargo.lock` 의 ndir 항목을 함께 고쳐 `cargo --locked` 가
# 계속 통과하게 한다. Cargo 쪽은 MAJOR.MINOR 만 의미가 있고 patch 는 0 으로 둔다.
set -eu

root=$(cd "$(dirname "$0")/.." && pwd)
cargo="$root/Cargo.toml"
lock="$root/Cargo.lock"
version_file="$root/VERSION"

current=$(tr -d ' \n' < "$version_file" 2>/dev/null || true)
[ -n "$current" ] || current=$(sed -n 's/^version = "\(.*\)"/\1/p' "$cargo" | head -1)
major=$(echo "$current" | cut -d. -f1)
minor=$(echo "$current" | cut -d. -f2)
patch=$(echo "$current" | cut -d. -f3)

case "${1:-show}" in
  show)
    printf '%s\n' "$current"
    exit 0
    ;;
  major)
    major=$((major + 1)); minor=0; patch=0
    ;;
  minor)
    minor=$((minor + 1)); patch=0
    ;;
  patch)
    patch=$((patch + 1))
    ;;
  set)
    value="${2:-}"
    case "$value" in
      [0-9]*.[0-9]*.[0-9]*) ;;
      *) echo "usage: $0 set MAJOR.MINOR.PATCH" >&2; exit 2 ;;
    esac
    major=$(echo "$value" | cut -d. -f1)
    minor=$(echo "$value" | cut -d. -f2)
    patch=$(echo "$value" | cut -d. -f3)
    ;;
  *)
    echo "usage: $0 [major|minor|patch|set X.Y.Z|show]" >&2
    exit 2
    ;;
esac

next="$major.$minor.$patch"
# VERSION 이 단일 기준이다.
printf '%s\n' "$next" > "$version_file"

# Cargo.toml 은 MAJOR.MINOR.0 — cargo 는 patch 를 쓰지 않지만 --locked 일관성을 위해 맞춘다.
cargo_version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$cargo" | head -1)
cargo_next="$next"
sed -i "s/^version = \"$cargo_version\"/version = \"$cargo_next\"/" "$cargo"

# Cargo.lock 의 `name = "ndir"` 바로 다음 줄 버전도 같이 맞춘다(--locked 유지).
if [ -f "$lock" ]; then
  awk -v old="$cargo_version" -v new="$cargo_next" '
    { line[NR] = $0 }
    END {
      for (i = 1; i <= NR; i++) {
        print line[i]
        if (line[i] == "name = \"ndir\"" && i + 1 <= NR &&
            line[i + 1] == "version = \"" old "\"") {
          print "version = \"" new "\""
          i++
        }
      }
    }' "$lock" > "$lock.tmp"
  mv "$lock.tmp" "$lock"
fi

printf '%s -> %s\n' "$current" "$next"

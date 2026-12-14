#!/bin/sh
# 버전 자리 하나를 올린다.
#
#   bump_version.sh major   # 첫 자리 — 손으로 정할 때만
#   bump_version.sh minor   # 가운데 자리 — git push 할 때 (patch 는 0 으로)
#   bump_version.sh patch   # 마지막 자리 — 새로 빌드될 때마다 (build.rs 가 .buildnum 으로 센다)
#   bump_version.sh show    # 지금 버전만 보여 준다
#
# 마지막 자리는 build.rs 가 .buildnum 으로 자동 증가시키므로 보통 부르지 않는다.
# Cargo.lock 의 ndir 항목도 함께 고쳐 `cargo --locked` 가 계속 통과하게 한다.
set -eu

root=$(cd "$(dirname "$0")/.." && pwd)
cargo="$root/Cargo.toml"
lock="$root/Cargo.lock"

current=$(sed -n 's/^version = "\(.*\)"/\1/p' "$cargo" | head -1)
major=$(echo "$current" | cut -d. -f1)
minor=$(echo "$current" | cut -d. -f2)
patch=$(echo "$current" | cut -d. -f3)

case "${1:-show}" in
  show)
    printf '%s.%s.%s\n' "$major" "$minor" "$patch"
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
  *)
    echo "usage: $0 [major|minor|patch|show]" >&2
    exit 2
    ;;
esac

next="$major.$minor.$patch"
sed -i "s/^version = \"$current\"/version = \"$next\"/" "$cargo"

# Cargo.lock 의 `name = "ndir"` 바로 다음 줄 버전도 같이 맞춘다(--locked 유지).
if [ -f "$lock" ]; then
  awk -v old="$current" -v new="$next" '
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

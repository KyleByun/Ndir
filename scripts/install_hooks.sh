#!/bin/sh
# 저장소에 들어 있는 훅(scripts/pre-push)을 .git/hooks 에 연결한다.
# .git/hooks 는 커밋되지 않으므로 새로 클론한 뒤 한 번 실행한다.
set -eu
root=$(git rev-parse --show-toplevel)
cd "$root"
mkdir -p .git/hooks

for hook in pre-push; do
  src="$root/scripts/$hook"
  dst="$root/.git/hooks/$hook"
  [ -f "$src" ] || { echo "missing $src" >&2; exit 1; }
  cp "$src" "$dst"
  chmod +x "$dst"
  printf 'installed %s\n' "$dst"
done

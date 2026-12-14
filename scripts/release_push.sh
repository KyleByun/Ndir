#!/bin/sh
# GitHub 으로 릴리스 push — 가운데 버전 자리를 올리고 커밋한 뒤 **한 번만** push 한다.
#
#   ./scripts/release_push.sh              # origin <현재 브랜치>
#   ./scripts/release_push.sh origin main  # 대상 지정
#   ./scripts/release_push.sh --dry-run    # 무엇이 바뀔지만 확인(로컬·원격 모두 그대로)
#
# `git push` 를 직접 하면 pre-push 훅이 거절한다(버전이 안 올라간 push 를 막는다).
# VERSION/Cargo.toml/Cargo.lock 만 커밋하며, 작업 중인 다른 변경은 건드리지 않는다.
set -eu

root=$(git rev-parse --show-toplevel)
cd "$root"

dry_run=0
remote=""
branch=""
for arg in "$@"; do
  case "$arg" in
    --dry-run) dry_run=1 ;;
    -*) printf 'unknown option: %s\n' "$arg" >&2; exit 2 ;;
    *)
      if [ -z "$remote" ]; then
        remote="$arg"
      elif [ -z "$branch" ]; then
        branch="$arg"
      else
        printf 'too many arguments\n' >&2; exit 2
      fi
      ;;
  esac
done
[ -n "$remote" ] || remote="origin"
[ -n "$branch" ] || branch=$(git rev-parse --abbrev-ref HEAD)
if [ "$branch" = "HEAD" ]; then
  printf 'detached HEAD — specify a branch: release_push.sh origin main\n' >&2
  exit 2
fi

# 버전 커밋은 **현재 브랜치**에 만들어진다. 다른 브랜치를 지정하면 그 커밋이 전송되지
# 않으므로, 부작용 전에 거절한다.
current_branch=$(git rev-parse --abbrev-ref HEAD)
if [ "$current_branch" != "$branch" ]; then
  printf 'release_push: current branch is "%s" but "%s" was requested.\n' \
    "$current_branch" "$branch" >&2
  printf 'Check out "%s" first (the version commit must be on the pushed branch).\n' \
    "$branch" >&2
  exit 2
fi

before=$(./scripts/bump_version.sh show)
minor=$(printf '%s' "$before" | cut -d. -f2)
next_minor=$((minor + 1))
next_version="$(printf '%s' "$before" | cut -d. -f1).${next_minor}.0"

if [ "$dry_run" -eq 1 ]; then
  printf 'would bump %s -> %s, commit VERSION/Cargo.toml/Cargo.lock, then:\n' \
    "$before" "$next_version"
  printf '  git push %s %s\n' "$remote" "$branch"
  # 바뀔 파일이 있는지 알려 준다(아무것도 쓰지 않는다).
  if [ -n "$(git status --porcelain -- VERSION Cargo.toml Cargo.lock)" ]; then
    printf 'pending version files:\n'
    git status --short -- VERSION Cargo.toml Cargo.lock
  fi
  exit 0
fi

./scripts/bump_version.sh minor >/dev/null
after=$(./scripts/bump_version.sh show)
printf 'version: %s -> %s\n' "$before" "$after"

git add VERSION Cargo.toml Cargo.lock
if ! git diff --cached --quiet -- VERSION Cargo.toml Cargo.lock; then
  git commit -m "Bump version to $after" -- VERSION Cargo.toml Cargo.lock >/dev/null
  printf 'committed "Bump version to %s"\n' "$after"
fi

# 한 번만 push 한다 — 종료 코드가 실제 결과와 일치한다.
git push "$remote" "$branch"

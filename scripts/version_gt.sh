#!/bin/sh
# $1 이 $2 보다 높은 버전인가(MAJOR.MINOR.PATCH 숫자 비교). 높으면 exit 0.
#   version_gt.sh 0.12.0 0.11.26   # 0
#   version_gt.sh 1.0.0  0.11.26   # 0
#   version_gt.sh 0.11.26 0.11.26  # 1
set -eu
[ "$#" -eq 2 ] || { echo "usage: $0 A B" >&2; exit 2; }
a_major=$(printf '%s' "$1" | cut -d. -f1)
a_minor=$(printf '%s' "$1" | cut -d. -f2)
a_patch=$(printf '%s' "$1" | cut -d. -f3)
b_major=$(printf '%s' "$2" | cut -d. -f1)
b_minor=$(printf '%s' "$2" | cut -d. -f2)
b_patch=$(printf '%s' "$2" | cut -d. -f3)
for pair in "$a_major $b_major" "$a_minor $b_minor" "$a_patch $b_patch"; do
  set -- $pair
  [ "$1" -gt "$2" ] && exit 0
  [ "$1" -lt "$2" ] && exit 1
done
exit 1

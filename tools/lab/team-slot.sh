#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Cooperative Linux test queue. One private local directory shared by all
# worktrees in a run. Keep the queue outside version control.
set -euo pipefail
die() { echo "team-slot: $*" >&2; exit 64; }
(( $# >= 4 )) || die 'usage: RADOUR_TEAM_DIR=... bash tools/lab/team-slot.sh ROLE small|app|rt LABEL COMMAND ...'
s=${RADOUR_TEAM_DIR:?set RADOUR_TEAM_DIR to a shared local directory}
[[ "$s" = /* && "$s" != / ]] || die 'absolute queue path required'
role=$1; kind=$2; name=$3; shift 3
[[ "$role" =~ ^[a-z][a-z0-9_-]{0,39}$ && "$name" =~ ^[a-zA-Z0-9][a-zA-Z0-9_.-]{0,59}$ ]] || die 'invalid role or label'
case "$kind" in
  small) slots=${RADOUR_TEAM_SMALL:-3}; jobs=1 ;;
  app) slots=1; jobs=${RADOUR_TEAM_JOBS:-2} ;;
  rt) slots=1; jobs=1 ;;
  *) die 'unknown job class' ;;
esac
mem=${RADOUR_TEAM_RAM_MIB:-5120}
disk=${RADOUR_TEAM_DISK_MIB:-25600}
limit=${RADOUR_TEAM_TIMEOUT:-600}
deadline=${RADOUR_TEAM_UNTIL:-0}
for number in "$mem" "$disk" "$limit" "$slots" "$jobs" "$deadline"; do
  [[ "$number" =~ ^(0|[1-9][0-9]{0,9})$ ]] || die 'limits must be decimal integers'
done
(( slots > 0 && slots <= 64 && jobs > 0 && limit > 0 )) || die 'invalid capacity or timeout'
mkdir -p "$s/locks" "$s/resources"
exec 6>>"$s/locks/$role.worker"
flock -n 6 || { echo "Role already occupied: $role" >&2; exit 75; }
stamp=$(date +%s)
record() {
  local line
  line="$(date -Iseconds) $role $kind $name $1 elapsed=$(( $(date +%s)-stamp )) pid=$$"
  printf '%s\n' "$line" > "$s/resources/$role.tmp.$$"
  mv "$s/resources/$role.tmp.$$" "$s/resources/$role.txt"
  ( flock -x 9; printf '%s\n' "$line" >> "$s/resources/history.log" ) 9>>"$s/locks/history.lock"
}
trap 'rc=$?; record "exit-$rc"' EXIT
record queue
can_start() {
  [[ ! -e "$s/STOP" && ! -e "$s/RELEASE" ]] || exit 76
  (( deadline == 0 || $(date +%s) < deadline )) || exit 76
  local m g
  m=$(awk '/^MemAvailable:/{print $2}' /proc/meminfo)
  g=$(df --output=avail -k "$s"|tail -1)
  if [[ -z "$m" || -z "$g" ]] || ((m < mem*1024 || g < disk*1024)); then
    record pressure
    echo 'Local memory or storage reserve reached' >&2
    exit 77
  fi
}
# Class slots first. Waiting for one must never delay an audio benchmark.
while :; do
  can_start
  for ((i=1;i<=slots;i++)); do
    exec 7>>"$s/locks/$kind.$i"
    if flock -n 7; then break 2; fi
    exec 7>&-
  done
  sleep 0.3
done
record "waiting-$i"
exec 8>>"$s/load.lock"
# Only one RT measurement can queue behind a running reader set. Stop
# admitting readers until the writer has acquired the exclusive lock.
exec 9>>"$s/locks/turn.lock"
mode=-s
if [[ "$kind" == rt ]]; then mode=-x; fi
while ! flock "$mode" -w 1 9; do can_start; done
while ! flock "$mode" -w 1 8; do can_start; done
exec 9>&-
can_start
record "running-$i"
export CARGO_BUILD_JOBS="$jobs" JOBS="$jobs" CARGO_NET_OFFLINE=true
if [[ "$kind" == small ]]; then export RUST_TEST_THREADS=1; fi
timeout -k 6 "$limit" "$@" 6>&- 7>&- 8>&-

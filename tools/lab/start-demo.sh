#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
set -euo pipefail
base="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
exec "$base/start.sh" "$base/Examples/Studio/Studio.ardour"

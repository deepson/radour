# SPDX-License-Identifier: GPL-3.0-or-later
"""Verify guarded locate operations with synthetic XML and a Dummy session."""
from test_mcp_cues import probe


if __name__ == "__main__":
    with probe("tools/lab/test_mcp_snapshot.cc") as run:
        run()

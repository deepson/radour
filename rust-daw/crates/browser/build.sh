#!/bin/sh
set -eu
here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$here/../../target}"
export CARGO_PROFILE_RELEASE_OPT_LEVEL=s CARGO_PROFILE_RELEASE_STRIP=symbols
cargo build --release --locked --offline --manifest-path "$here/Cargo.toml" -p daw-browser --target wasm32-unknown-unknown
python3 - "$here/index.html" "$CARGO_TARGET_DIR/wasm32-unknown-unknown/release/daw_browser.wasm" "${1:-$CARGO_TARGET_DIR/browser/index.html}" <<'PY'
from pathlib import Path
import base64, sys
template, wasm, output = map(Path, sys.argv[1:])
assert template.resolve() != output.resolve()
text = template.read_text(encoding="utf-8")
assert text.count("__DAW_WASM__") == 1
output.parent.mkdir(parents=True, exist_ok=True)
output.write_text(text.replace("__DAW_WASM__", base64.b64encode(wasm.read_bytes()).decode("ascii")), encoding="utf-8")
print(output.resolve())
PY

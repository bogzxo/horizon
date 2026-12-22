#!/usr/bin/env bash
set -euo pipefail

EXAMPLE="web_canvas"
BUILD_ALL=0
RELEASE=0
WITH_DEFAULT_FEATURES=0
FEATURES=""
INSTALL_TOOLS=0
SKIP_VERIFY=0
POSITIONAL_SET=0

while [ "$#" -gt 0 ]; do
  case "$1" in
    --all)
      BUILD_ALL=1
      shift
      ;;
    --release)
      RELEASE=1
      shift
      ;;
    --with-default-features)
      WITH_DEFAULT_FEATURES=1
      shift
      ;;
    --features)
      FEATURES="${2:?missing value for --features}"
      shift 2
      ;;
    --install-tools)
      INSTALL_TOOLS=1
      shift
      ;;
    --skip-verify)
      SKIP_VERIFY=1
      shift
      ;;
    -h|--help)
      echo "Usage: $0 [example] [--all] [--release] [--with-default-features] [--features <list>] [--install-tools] [--skip-verify]"
      exit 0
      ;;
    -*)
      echo "Unknown option: $1" >&2
      exit 1
      ;;
    *)
      if [ "$POSITIONAL_SET" -eq 0 ]; then
        EXAMPLE="$1"
        POSITIONAL_SET=1
        shift
      else
        echo "Unexpected argument: $1" >&2
        exit 1
      fi
      ;;
  esac
done

WEB_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
RUST_ROOT="$(cd "$WEB_DIR/.." && pwd)"
MANIFEST="$RUST_ROOT/Cargo.toml"
LOCKFILE="$RUST_ROOT/Cargo.lock"

# Ensure Cargo/Rustup binaries are discoverable without manual PATH setup.
for bin_dir in "${CARGO_HOME:-}/bin" "$HOME/.cargo/bin"; do
  if [ -n "$bin_dir" ] && [ -d "$bin_dir" ] && [[ ":$PATH:" != *":$bin_dir:"* ]]; then
    PATH="$bin_dir:$PATH"
  fi
done
export PATH

command -v cargo >/dev/null 2>&1 || { echo "cargo not found on PATH or in ~/.cargo/bin." >&2; exit 1; }

if command -v rustup >/dev/null 2>&1; then
  if ! rustup target list --installed | grep -qx "wasm32-unknown-unknown"; then
    if [ "$INSTALL_TOOLS" -eq 1 ]; then
      echo "==> rustup target add wasm32-unknown-unknown"
      rustup target add wasm32-unknown-unknown
    else
      echo "Missing wasm32-unknown-unknown target. Run 'rustup target add wasm32-unknown-unknown' or pass --install-tools." >&2
      exit 1
    fi
  fi
fi

EXPECTED_VER=""
if [ -f "$LOCKFILE" ]; then
  EXPECTED_VER="$(awk '/^name = "wasm-bindgen"$/{getline; if ($0 ~ /^version = "/) { gsub(/^version = "|"$/, ""); print; exit }}' "$LOCKFILE")"
fi
if [ -z "$EXPECTED_VER" ]; then
  EXPECTED_VER="$(cargo pkgid --manifest-path "$MANIFEST" wasm-bindgen 2>/dev/null | sed -n 's/.*@\([0-9.]*\).*/\1/p' || true)"
fi

LOCAL_TOOLS="$RUST_ROOT/target/tools"
BINDGEN=""
for candidate in \
  "$LOCAL_TOOLS/bin/wasm-bindgen" \
  "$LOCAL_TOOLS/bin/wasm-bindgen.exe" \
  "${CARGO_HOME:-}/bin/wasm-bindgen" \
  "$HOME/.cargo/bin/wasm-bindgen" \
  "$(command -v wasm-bindgen 2>/dev/null || true)"; do
  if [ -n "$candidate" ] && [ -x "$candidate" ]; then
    VER_OUT="$("$candidate" --version 2>/dev/null || true)"
    if [ -z "$EXPECTED_VER" ] || echo "$VER_OUT" | grep -Eq "(^|[^0-9.])${EXPECTED_VER//./\\.}([^0-9.]|$)"; then
      BINDGEN="$candidate"
      break
    fi
  fi
done

if [ -z "$BINDGEN" ]; then
  if [ "$INSTALL_TOOLS" -eq 1 ] && [ -n "$EXPECTED_VER" ]; then
    echo "==> cargo install wasm-bindgen-cli --version $EXPECTED_VER --locked --root $LOCAL_TOOLS"
    cargo install wasm-bindgen-cli --version "$EXPECTED_VER" --locked --root "$LOCAL_TOOLS"
    BINDGEN="$LOCAL_TOOLS/bin/wasm-bindgen"
  else
    echo "wasm-bindgen CLI ${EXPECTED_VER:-<Cargo.lock>} not found. Pass --install-tools or run: cargo install wasm-bindgen-cli --version $EXPECTED_VER --locked --root $LOCAL_TOOLS" >&2
    exit 1
  fi
fi

if [ "$BUILD_ALL" -eq 1 ]; then
  EXAMPLES=()
  while IFS=, read -r name _; do
    if [[ "$name" != example && -n "$name" ]]; then EXAMPLES+=("$name"); fi
  done < "$WEB_DIR/examples.csv"
else
  EXAMPLES=("$EXAMPLE")
fi

TARGET_ROOT="${CARGO_TARGET_DIR:-$RUST_ROOT/target}"
WEB_OUT_ROOT="$TARGET_ROOT/web"
mkdir -p "$WEB_OUT_ROOT"
PACKAGED_HTML="$WEB_OUT_ROOT/index.html"
sed 's|content="../target/web"|content="."|' "$WEB_DIR/index.html" > "$PACKAGED_HTML"

verify_bundle() {
  local ex="$1"
  local out_dir="$2"
  local js_path="$out_dir/${ex}.js"
  local wasm_path="$out_dir/${ex}_bg.wasm"
  local dts_path="$out_dir/${ex}.d.ts"
  local wasm_dts_path="$out_dir/${ex}_bg.wasm.d.ts"

  for f in "$js_path" "$wasm_path" "$dts_path" "$wasm_dts_path" "$PACKAGED_HTML"; do
    [ -s "$f" ] || { echo "Missing or empty artifact: $f" >&2; exit 1; }
  done

  grep -q 'id="horizon-canvas"' "$PACKAGED_HTML" || { echo "Missing #horizon-canvas in $PACKAGED_HTML" >&2; exit 1; }
  grep -q 'navigator\.gpu' "$PACKAGED_HTML" || { echo "Missing navigator.gpu diagnosis in $PACKAGED_HTML" >&2; exit 1; }
  if grep -Eq 'getContext[[:space:]]*\([[:space:]]*["'\''](webgl|webgl2|experimental-webgl|2d)["'\'']' "$PACKAGED_HTML"; then
    echo "HTML entry must not implement a WebGL/2D fallback." >&2
    exit 1
  fi

  if [[ "$ex" == web_canvas ]]; then
    cmp "$WEB_DIR/brush.txt" "$out_dir/brush.txt"
    cmp "$WEB_DIR/canvas/manifest.txt" "$out_dir/canvas/manifest.txt"
    while IFS= read -r file; do
      file="${file%$'\r'}"
      cmp "$WEB_DIR/$file" "$out_dir/$file"
    done < "$WEB_DIR/canvas/manifest.txt"
  fi
  if [[ "$ex" == gallery2d ]]; then grep -q 'horizon-report' "$PACKAGED_HTML"; fi
  local magic
  magic="$(od -An -tx1 -N8 "$wasm_path" | tr -d ' \n')"
  [ "$magic" = "0061736d01000000" ] || { echo "Invalid Wasm magic/version in $wasm_path ($magic)" >&2; exit 1; }

  grep -q "${ex}_bg.wasm" "$js_path" || { echo "Glue $js_path missing ${ex}_bg.wasm reference." >&2; exit 1; }
  grep -q 'initSync' "$js_path" || { echo "Glue $js_path missing initSync export." >&2; exit 1; }
  for sym in requestAdapter requestDevice getCurrentTexture getContext requestAnimationFrame; do
    grep -q "$sym" "$js_path" || { echo "Glue $js_path missing WebGPU/Canvas symbol '$sym'." >&2; exit 1; }
  done

  echo "Verified $ex bundle ($wasm_path)."
}

for ex in "${EXAMPLES[@]}"; do
  case "$ex" in
    *[!A-Za-z0-9_-]*|"")
      echo "Invalid example name '$ex'." >&2
      exit 1
      ;;
  esac

  EX_SRC="$RUST_ROOT/examples/${ex}.rs"
  [ -f "$EX_SRC" ] || { echo "Example source not found: $EX_SRC" >&2; exit 1; }

  EX_FEATURES="$FEATURES"
  if [ "$WITH_DEFAULT_FEATURES" -eq 0 ] && [ -z "$EX_FEATURES" ]; then
    EX_FEATURES="$(awk -F, -v name="$ex" '$1 == name { print $2 }' "$WEB_DIR/examples.csv" | tr -d '\r' | tr '+' ',')"
    EX_FEATURES="${EX_FEATURES:-gameplay,assets,tools,audio,editor,effects}"
  fi

  CARGO_ARGS=(
    build
    --manifest-path "$MANIFEST"
    --target wasm32-unknown-unknown
    --example "$ex"
  )
  if [ "$WITH_DEFAULT_FEATURES" -eq 0 ]; then
    CARGO_ARGS+=(--no-default-features)
  fi
  if [ -n "$EX_FEATURES" ]; then
    CARGO_ARGS+=(--features "$EX_FEATURES")
  fi
  PROFILE="debug"
  if [ "$RELEASE" -eq 1 ]; then
    CARGO_ARGS+=(--release)
    PROFILE="release"
  fi

  echo "==> cargo ${CARGO_ARGS[*]}"
  cargo "${CARGO_ARGS[@]}"

  WASM_INPUT="$TARGET_ROOT/wasm32-unknown-unknown/$PROFILE/examples/${ex}.wasm"
  OUT_DIR="$WEB_OUT_ROOT/$ex"
  mkdir -p "$OUT_DIR"
  if [[ "$ex" == web_canvas ]]; then
    cp "$WEB_DIR/brush.txt" "$OUT_DIR/brush.txt"
    mkdir -p "$OUT_DIR/canvas"
    cp -R "$WEB_DIR/canvas/." "$OUT_DIR/canvas/"
  fi

  echo "==> $BINDGEN --target web --out-dir $OUT_DIR --out-name $ex $WASM_INPUT"
  "$BINDGEN" --target web --out-dir "$OUT_DIR" --out-name "$ex" "$WASM_INPUT"

  if [ "$SKIP_VERIFY" -eq 0 ]; then
    verify_bundle "$ex" "$OUT_DIR"
  fi
done

echo "Packaged WebGPU output under $WEB_OUT_ROOT"

#!/usr/bin/env bash
# Build a Linux Harbor candidate. Cross builds supply Cargo's target CC/AR/linker.
set -euo pipefail
cd "$(dirname "$0")/../.."
target=${1:-aarch64-unknown-linux-musl}
case "$target" in
  aarch64-unknown-linux-musl) platform=linux/arm64 ;;
  x86_64-unknown-linux-musl) platform=linux/amd64 ;;
  *) echo "Unsupported Harbor target: $target" >&2; exit 2 ;;
esac
build=${CARGO_TARGET_DIR:-$PWD/target}
mkdir -p "$build"
build=$(cd "$build" && pwd -P)
# Cache under Cargo's build directory only for identical preparation inputs.
key=$(python3 -c 'import hashlib, pathlib, sys
print(hashlib.sha256(b"".join(pathlib.Path(p).read_bytes() for p in sys.argv[1:])).hexdigest())' \
  runtimes/python/{manifest.json,LICENSE.build-standalone} scripts/{prepare-python,runtime_payload}.py)
export DIAL_BUNDLED_PYTHON_DIR="$build/harbor-python/$key/$target"
if [[ ! -d $DIAL_BUNDLED_PYTHON_DIR ]]; then
  python3 scripts/prepare-python.py --target "$target" --output "$DIAL_BUNDLED_PYTHON_DIR"
fi
cargo rustc --locked -p dial --profile local --target "$target" --target-dir "$build" --bin dial -- "${@:2}"
# Probe a private snapshot so a concurrent rebuild cannot replace the tested bytes.
out="$build/harbor/$target"
mkdir -p "$out"
stage=$(mktemp -d "$out/.probe.XXXXXX")
trap 'rm -f "$stage/dial" "$stage/loader"; rmdir "$stage"' EXIT
binary="$stage/dial"
cp "$build/$target/local/dial" "$binary"
# Dial is static, but CPython needs the musl loader. For bare glibc task images
# simulate the adapter's musl prerequisite without changing the task image.
mounts=()
if [[ -n ${HARBOR_MUSL_IMAGE:-} ]]; then
  loader="/lib/ld-musl-${target%%-*}.so.1"
  docker run --rm --network none --platform "$platform" --entrypoint /bin/cat \
    "$HARBOR_MUSL_IMAGE" "$loader" > "$stage/loader"
  chmod 755 "$stage/loader"
  mounts+=(--mount "type=bind,src=$stage/loader,dst=$loader,readonly")
fi
report=$(docker run --rm --platform "$platform" --network none \
  --mount "type=bind,src=$binary,dst=/dial,readonly" --entrypoint /dial \
  -e PATH= -e PYTHONHOME=/invalid -e PYTHONPATH=/invalid \
  ${mounts[@]+"${mounts[@]}"} "${HARBOR_SMOKE_IMAGE:-alpine:3.22}" __installed-smoke --require-bundled-python)
python3 - "$report" <<'PY'
import json, sys
with open('runtimes/python/manifest.json') as f:
    version = json.load(f)['version']
if json.loads(sys.argv[1]) != {'schema_version': 1, 'python_version': version, 'checks': ['bundled-python']}:
    sys.exit('Harbor candidate did not prove bundled CPython ' + version)
print('Harbor smoke passed: bundled CPython ' + version)
PY
mv "$binary" "$out/dial"
echo "$out/dial"

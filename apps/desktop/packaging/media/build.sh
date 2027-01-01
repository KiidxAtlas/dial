#!/usr/bin/env bash
# Build standalone LGPL tools, not linked into Dial. Ship corresponding source alongside them.
set -euo pipefail
out=$1
target=$2
mkdir -p "$out/bin"
out=$(cd "$out" && pwd)
version=8.1.4
archive=ffmpeg-$version.tar.xz
digest=8155bdaf6640bfcec206d543a152832d1737a225eb64edf7d9e4f912f0f04bac
work=$(mktemp -d)
cd "$work"
curl -fsSL --retry 3 "https://ffmpeg.org/releases/$archive" -o "$archive"
python -c 'import hashlib,sys; sys.exit(hashlib.sha256(open(sys.argv[1],"rb").read()).hexdigest()!=sys.argv[2])' "$archive" "$digest"
tar xf "$archive"
cp "$archive" "$out/"
cd "ffmpeg-$version"
flags=(--disable-autodetect --disable-debug --disable-doc --disable-network --disable-ffplay --disable-x86asm --disable-indevs --enable-indev=lavfi --disable-outdevs)
suffix=''
case "$target" in
  *apple-darwin)
    arch=${target%%-*}; [[ $arch != aarch64 ]] || arch=arm64
    flags+=(--enable-cross-compile --target-os=darwin --arch="${target%%-*}" --cc="clang -arch $arch" --enable-videotoolbox --enable-audiotoolbox --enable-zlib) ;;
  *windows-msvc)
    suffix=.exe
    # The make on GitHub's Windows PATH is MinGW's. It starts sh through a Windows command line, which
    # halves the backslashes in FFmpeg's dependency rule. FFmpeg's MSVC build needs MSYS2's own make.
    pacman -S --needed --noconfirm --noprogressbar make
    # FFmpeg 8.1's MediaFoundation encoder doesn't compile without d3d11va, which
    # --disable-autodetect turns off (fixed upstream in 7070fe638e).
    flags+=(--toolchain=msvc --arch="${target%%-*}" --disable-asm --enable-d3d11va --enable-mediafoundation) ;;
  *linux-gnu) flags+=(--enable-zlib) ;;
  *) exit 1 ;;
esac
./configure "${flags[@]}"
make -j"${MEDIA_JOBS:-4}" ffmpeg$suffix ffprobe$suffix
cp COPYING.LGPLv2.1 "$out/"
{
  printf 'FFmpeg %s (https://ffmpeg.org), unmodified, LGPL 2.1 or later.\n./configure' "$version"
  printf ' %q' "${flags[@]}"
  printf '\nmake ffmpeg%s ffprobe%s\n' "$suffix" "$suffix"
} > "$out/NOTICE.txt"
for name in ffmpeg ffprobe; do
  cp "$name$suffix" "$out/bin/"
  "$out/bin/$name$suffix" -version
  if [[ $target == *apple-darwin ]]; then
    codesign --force --options runtime --sign - "$out/bin/$name"
  fi
done
./ffmpeg$suffix -v error -f lavfi -i color=s=160x90:d=1 -c:v mpeg4 test.mp4
test "$(./ffprobe$suffix -v error -show_entries stream=width,height -of csv=p=0 test.mp4 | tr -d '\r')" = 160,90
./ffmpeg$suffix -v error -i test.mp4 -frames:v 1 test.jpg
test -s test.jpg

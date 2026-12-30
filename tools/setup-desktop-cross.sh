#!/usr/bin/env bash
# Download what an x86_64 Linux host needs to cross-build one desktop target:
#   tools/setup-desktop-cross.sh TARGET DIR
# DIR then goes to `tools/build-desktop.py --cross DIR TARGET`. Needs curl,
# tar, xz, and LLVM (clang, llvm-ar, llvm-lib; set LLVM_BIN if not on PATH).
# Windows targets download Microsoft's CRT and Windows SDK with xwin, which
# accepts their licence.
# macOS targets use no Apple SDK. See docs/build-desktop.md.
set -euo pipefail

target=${1:?usage: setup-desktop-cross.sh TARGET DIR}
mkdir -p "${2:?usage: setup-desktop-cross.sh TARGET DIR}"
dir=$(cd "$2" && pwd)
scratch=$(mktemp -d "$dir/download.XXXXXX")
trap 'rm -rf "$scratch"' EXIT

# download URL SHA256 FILE
download() {
    curl --fail --silent --show-error --location --retry 3 "$1" -o "$3"
    printf '%s  %s\n' "$2" "$3" | sha256sum --check --quiet
}

mkdir -p "$dir/bin"
for tool in clang llvm-ar llvm-lib; do
    path=$(PATH="${LLVM_BIN:+$LLVM_BIN:}$PATH" command -v "$tool") ||
        { echo "error: $tool not found; install clang and llvm, or set LLVM_BIN" >&2; exit 1; }
    ln -sf "$path" "$dir/bin/$tool"
done
ln -sf "$(readlink "$dir/bin/clang")" "$dir/bin/clang-cl"

case "$target" in
    x86_64-pc-windows-msvc | aarch64-pc-windows-msvc)
        [[ -d "$dir/windows" ]] && exit 0
        download https://github.com/Jake-Shadle/xwin/releases/download/0.8.0/xwin-0.8.0-x86_64-unknown-linux-musl.tar.gz \
            8a354e12475dd154d0a2d3084eefd2c105f872ec8062965baaa7e9f2f76fe611 "$scratch/xwin.tar.gz"
        tar -xzf "$scratch/xwin.tar.gz" -C "$scratch" --strip-components=1
        # Microsoft's own channel file moves with each Visual Studio release.
        # Pin one package manifest; xwin checks every payload hash it lists.
        id=f026598c793676fad0c8dfd413108f108123689687c6f04063d6d8119c11bcb4
        url="https://download.visualstudio.microsoft.com/download/pr/818333a1-5ddd-4c7f-90ab-8c5c9d9fe944/$id/VisualStudio.vsman"
        mkdir -p "$scratch/cache/dl"
        download "$url" bd78f6c7cb9edc1e9247ef071a42c47fb0a5fe5c5636a118744c8388d801dae1 \
            "$scratch/cache/dl/pkg_manifest_$id.vsman"
        cat > "$scratch/channel.json" <<JSON
{"channelItems":[{"id":"Microsoft.VisualStudio.Manifests.VisualStudio","version":"17.14.38010.16","type":"Manifest","payloads":[{"fileName":"VisualStudio.vsman","sha256":"$id","size":30443625,"url":"$url"}]}]}
JSON
        "$scratch/xwin" --accept-license --http-retry 5 --arch "${target%%-*}" --cache-dir "$scratch/cache" \
            --manifest "$scratch/channel.json" --crt-version 14.44.17.14 --sdk-version 10.0.22621 \
            splat --output "$scratch/splat"
        mv "$scratch/splat" "$dir/windows"
        ;;
    x86_64-apple-darwin | aarch64-apple-darwin)
        [[ -f "$dir/libSystem.tbd" ]] && exit 0
        # Zig ships the export list of macOS's libSystem; nothing else is used.
        download https://ziglang.org/download/0.17.1/zig-x86_64-linux-0.17.1.tar.xz \
            3581863e3cbcfd0fce0efc682ce7e9e93da96668a977791d356a26d2a7e9b17a "$scratch/zig.tar.xz"
        tar -xJf "$scratch/zig.tar.xz" -C "$scratch" --strip-components=4 \
            zig-x86_64-linux-0.17.1/lib/libc/darwin/libSystem.tbd
        mv "$scratch/libSystem.tbd" "$dir/libSystem.tbd"
        ;;
    *) echo "error: unsupported target $target" >&2; exit 2 ;;
esac

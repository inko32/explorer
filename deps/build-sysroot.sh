#!/bin/bash
# Build the static system libraries the explorer link needs that Arch does
# not ship as .a: libffi, zlib, libmount, libblkid (the last two without
# systemd, so the -lsystemd/-lsysprof tail of `pkg-config --static` is gone)
# and libxkbcommon (winit/sctk keyboard handling).
#
# Artifacts land in $1 (default $TMPROOT/sysroot); everything stays in
# tmpfs per the Makefile HARD RULE. Idempotent: skips on the stamp file
# (libxkbcommon keeps its own stamp: it was added after sysroots existed).
set -euo pipefail

SYSROOT="${1:-${TMPROOT:-/tmp/zramfs_inkodaily/explorer-rs-build}/sysroot}"
DISTFILES="$(dirname "$SYSROOT")/distfiles"
STAMP="$SYSROOT/.stamp"
JOBS="$(nproc)"

ZLIB_VER=1.3.1
FFI_VER=3.4.6
UTILLINUX_VER=2.40.4
# Matches the system libxkbcommon.so.0.13.3 soname (ABI parity with the
# version the Rust wrappers were written against; same discipline as
# blood-demo's build-gui-sysroot.sh).
XKBCOMMON_VER=1.13.3

# lib/ must exist before the sysprof stub and the libgcc_s shim below:
# both write archives/linker scripts straight into it (ar does not create
# parent dirs), and on a fresh tmpfs nothing has created it yet.
mkdir -p "$SYSROOT" "$SYSROOT/lib" "$DISTFILES"

# Stub for the sysprof-capture symbols Arch's static libglib-2.0.a
# references (see deps/sysprof-stub.c). Rebuilt every run; cheap, and
# lives outside the stamp because it was added after sysroots existed.
echo "==> building sysprof stub"
gcc -O2 -c "$(dirname "$0")/sysprof-stub.c" -o "$DISTFILES/sysprof-stub.o"
ar rcs "$SYSROOT/lib/libsysprof-stub.a" "$DISTFILES/sysprof-stub.o"

# Static libgcc shim: a linker script named libgcc_s.so that pulls in
# gcc's static libgcc.a + libgcc_eh.a instead of the shared unwinder.
# Our -L precedes /usr/lib so ld resolves -lgcc_s here. Safe because no
# C++ exceptions cross the dlopened 7z.so boundary (plain COM ABI) and
# the plugin carries its own unwinder. libgcc_s/libm/libc cannot all be
# static: libc.so.6 is the dlopen provider 7z.so/wgpu/winit require.
echo "==> building static libgcc shim"
LIBGCC_A="$(gcc -print-file-name=libgcc.a)"
LIBGCC_EH_A="$(gcc -print-file-name=libgcc_eh.a)"
printf 'INPUT ( %s %s )\n' "$LIBGCC_A" "$LIBGCC_EH_A" > "$SYSROOT/lib/libgcc_s.so"

fetch() { # fetch <url> <tarball-name>
    local url="$1" out="$DISTFILES/$2"
    if [ ! -f "$out" ]; then
        echo "==> downloading $2"
        curl -fL --retry 3 -o "$out" "$url"
    fi
}

# libxkbcommon gets its own stamp (rather than joining the big stamp
# below): the archive must also materialize on sysroots that were already
# stamped before xkbcommon was added.
XKBCOMMON_STAMP="$SYSROOT/.xkbcommon-stamp"
if [ ! -f "$XKBCOMMON_STAMP" ]; then
    fetch "https://github.com/xkbcommon/libxkbcommon/archive/refs/tags/xkbcommon-$XKBCOMMON_VER.tar.gz" "libxkbcommon-$XKBCOMMON_VER.tar.gz"
    echo "==> building libxkbcommon $XKBCOMMON_VER (static)"
    # github archive tarballs unpack to <repo>-<tag> (|| true: head
    # closes the pipe early and pipefail would turn tar's SIGPIPE fatal)
    d="$(tar -tzf "$DISTFILES/libxkbcommon-$XKBCOMMON_VER.tar.gz" | head -1 | cut -d/ -f1 || true)"
    rm -rf "$DISTFILES/$d"
    tar -xzf "$DISTFILES/libxkbcommon-$XKBCOMMON_VER.tar.gz" -C "$DISTFILES"
    ( cd "$DISTFILES/$d"
      meson setup b . --prefix="$SYSROOT" --default-library=static \
          -Denable-x11=false -Denable-wayland=false -Denable-docs=false \
          -Denable-tools=false \
          -Dxkb-config-root=/usr/share/X11/xkb -Dx-locale-root=/usr/share/X11/locale
      # build only the library archive: the tool/test binaries hit static
      # link-order issues (same reason as blood-demo's gui sysroot), and
      # meson install expects the unbuilt xkbregistry sibling — nothing
      # here pkg-config-probes xkbcommon (pure-Rust externs), so the .a
      # is all the sysroot needs to provide
      ninja -C b libxkbcommon.a
      install -Dm644 b/libxkbcommon.a "$SYSROOT/lib/libxkbcommon.a" )
    touch "$XKBCOMMON_STAMP"
fi

if [ -f "$STAMP" ]; then
    echo "==> sysroot already built ($STAMP), nothing to do"
    exit 0
fi

build_zlib() {
    fetch "https://zlib.net/fossils/zlib-$ZLIB_VER.tar.gz" "zlib-$ZLIB_VER.tar.gz"
    echo "==> building zlib $ZLIB_VER (static)"
    rm -rf "$DISTFILES/zlib-$ZLIB_VER"
    tar -xzf "$DISTFILES/zlib-$ZLIB_VER.tar.gz" -C "$DISTFILES"
    ( cd "$DISTFILES/zlib-$ZLIB_VER"
      ./configure --static --prefix="$SYSROOT"
      make -j"$JOBS" libz.a
      make install )
}

build_libffi() {
    fetch "https://github.com/libffi/libffi/releases/download/v$FFI_VER/libffi-$FFI_VER.tar.gz" "libffi-$FFI_VER.tar.gz"
    echo "==> building libffi $FFI_VER (static)"
    rm -rf "$DISTFILES/libffi-$FFI_VER"
    tar -xzf "$DISTFILES/libffi-$FFI_VER.tar.gz" -C "$DISTFILES"
    ( cd "$DISTFILES/libffi-$FFI_VER"
      ./configure --prefix="$SYSROOT" --enable-static --disable-shared \
          --disable-docs
      make -j"$JOBS"
      make install )
}

build_libmount() {
    fetch "https://www.kernel.org/pub/linux/utils/util-linux/v${UTILLINUX_VER%.*}/util-linux-$UTILLINUX_VER.tar.xz" "util-linux-$UTILLINUX_VER.tar.xz"
    echo "==> building util-linux $UTILLINUX_VER (libmount+libblkid, static, no systemd)"
    rm -rf "$DISTFILES/util-linux-$UTILLINUX_VER"
    tar -xJf "$DISTFILES/util-linux-$UTILLINUX_VER.tar.xz" -C "$DISTFILES"
    ( cd "$DISTFILES/util-linux-$UTILLINUX_VER"
      ./configure --prefix="$SYSROOT" \
          --disable-all-programs \
          --enable-libmount --enable-libblkid \
          --enable-static --disable-shared \
          --disable-nls --disable-bash-completion --disable-dependency-tracking \
          --without-systemd --without-udev --without-libeconf --without-libz \
          --without-tinfo --without-readline
      make -j"$JOBS" libmount.la libblkid.la
      make install-strip ) || { make -j"$JOBS" && make install; }
}

build_zlib
build_libffi
build_libmount

touch "$STAMP"
echo "==> sysroot ready: $SYSROOT"
ls -la "$SYSROOT/lib" | grep -E "\.a$"

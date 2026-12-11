FROM debian:trixie-slim@sha256:a29215f6a35e51e22adffa17f89e9d2ef06214e64a2bad10d765c46aea49f11f
LABEL org.opencontainers.image.title="peacecraft-original-reference" \
      org.opencontainers.image.description="Local Wine/Xvfb reference runtime for the original Warcraft III executable (not a shipped product image)" \
      org.opencontainers.image.licenses="MIT OR Apache-2.0"
# One apt layer: a single lists snapshot for every package below. Splitting
# `apt-get update` + install across layers shipped three stale index
# snapshots and three list purges for no benefit. The package set is
# unchanged (x11-xserver-utils was added last for the xrandr --current
# calibration gate).
RUN dpkg --add-architecture i386 \
 && apt-get update \
 && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends wine wine32:i386 wine64 xvfb xauth xdotool x11-utils x11-xserver-utils imagemagick mesa-utils libgl1:i386 libglx-mesa0:i386 libgl1-mesa-dri:i386 libgl1-mesa-dri libasound2-plugins:i386 pulseaudio pulseaudio-utils gstreamer1.0-plugins-base:i386 gstreamer1.0-plugins-good:i386 gstreamer1.0-libav:i386 \
 && rm -rf /var/lib/apt/lists/*
ENV HOME=/run/reference/home WINEPREFIX=/run/reference/prefix DISPLAY=:99 LIBGL_ALWAYS_SOFTWARE=1 WINEDEBUG=-all WINEDLLOVERRIDES=winemenubuilder.exe=d XDG_RUNTIME_DIR=/run/reference/audio
WORKDIR /run/reference
# The harness launches with `--user <host-uid>:<host-gid>` against the bind
# mount (reference.py); default to nobody so a bare `docker run` never starts
# as root. The session script's trap cleans up on TERM.
USER nobody:nogroup
STOPSIGNAL SIGTERM

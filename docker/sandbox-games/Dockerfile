# A sandbox image for running Windows game builds (Unity, Unreal) headless:
# GE-Proton without the Steam runtime, an Xvfb virtual display, and the
# Vulkan loader. The NVIDIA driver comes from the host through
# `open_sandbox(gpu: true)`, which also sets NVIDIA_DRIVER_CAPABILITIES=all.
#
#   docker build -t hosting-gpu/sandbox-games:ge-proton11-16 docker/sandbox-games
#
# Then open a sandbox with image `hosting-gpu/sandbox-games:ge-proton11-16`
# and run a game with `run-windows-game Game.exe -args...`.
FROM ubuntu:24.04

ARG PROTON=GE-Proton11-16
ARG PROTON_ASSET=GE-Proton11-16-x86_64

ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update && apt-get install -y --no-install-recommends \
        ca-certificates curl xz-utils python3 procps \
        xvfb xauth x11-utils \
        libvulkan1 vulkan-tools libgl1 libegl1 libglx0 \
        libx11-6 libx11-xcb1 libxext6 libxrender1 libxrandr2 libxi6 libxcursor1 \
        libxcomposite1 libxinerama1 libxfixes3 libxxf86vm1 libxkbcommon0 libxkbcommon-x11-0 \
        libfreetype6 libfontconfig1 fonts-dejavu-core libgnutls30t64 libdbus-1-3 \
        libasound2t64 libpulse0 libudev1 libsdl2-2.0-0 \
    && rm -rf /var/lib/apt/lists/*

RUN set -eux; \
    base="https://github.com/GloriousEggroll/proton-ge-custom/releases/download/${PROTON}"; \
    cd /tmp; \
    curl -fsSLO "$base/${PROTON_ASSET}.tar.gz"; \
    curl -fsSLO "$base/${PROTON_ASSET}.sha512sum"; \
    sha512sum -c "${PROTON_ASSET}.sha512sum"; \
    mkdir -p /opt/proton; \
    tar -xzf "${PROTON_ASSET}.tar.gz" -C /opt/proton --strip-components=1; \
    rm -f "${PROTON_ASSET}.tar.gz" "${PROTON_ASSET}.sha512sum"; \
    mkdir -p /opt/steam-stub

COPY run-windows-game /usr/local/bin/run-windows-game
RUN chmod 755 /usr/local/bin/run-windows-game

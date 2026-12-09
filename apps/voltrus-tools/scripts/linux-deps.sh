#!/usr/bin/env bash
# The Ubuntu packages Voltrus Tools needs to build (GPUI's libraries, libudev for serial ports, libdbus for Bluetooth)
# and to start without a desktop in CI (Xvfb, Mesa's software Vulkan, ImageMagick for screenshots).
set -euo pipefail
sudo apt-get update -q
sudo apt-get install -y -q --no-install-recommends \
  pkg-config libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libvulkan-dev libfontconfig-dev libfreetype-dev \
  libx11-dev libx11-xcb-dev libxcb1-dev libudev-dev libdbus-1-dev libssl-dev \
  xvfb xauth openbox mesa-vulkan-drivers libvulkan1 imagemagick file

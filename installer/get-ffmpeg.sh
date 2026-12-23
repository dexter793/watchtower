#!/usr/bin/env bash
# Fetches the LGPL build of ffmpeg for Windows into ./ffmpeg
set -euo pipefail
gh release download latest -R BtbN/FFmpeg-Builds -p "ffmpeg-n8.1-latest-win64-lgpl-shared-8.1.zip" -O ffmpeg.zip
7z x -y ffmpeg.zip -offmpeg-all > /dev/null
mkdir -p ffmpeg
cp ffmpeg-all/*/bin/ffmpeg.exe ffmpeg-all/*/bin/*.dll ffmpeg/
cp ffmpeg-all/*/LICENSE.txt ffmpeg/FFMPEG-LICENSE.txt
ffmpeg/ffmpeg.exe -version | head -1

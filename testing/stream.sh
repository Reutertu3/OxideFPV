#!/usr/bin/env bash
# Sends a test picture as RTP (H.264 or H.265) to UDP 127.0.0.1:5600, as majestic does. For the emulator, first:
#   adb emu redir add udp:5600:5600
# Usage: testing/stream.sh [h264|h265] [host] [port]
set -euo pipefail
codec=${1:-h264}
host=${2:-127.0.0.1}
port=${3:-5600}
case "$codec" in
    h264) enc=(-c:v libx264 -preset ultrafast -tune zerolatency -x264-params repeat-headers=1:keyint=30) ;;
    h265) enc=(-c:v libx265 -preset ultrafast -tune zerolatency -x265-params repeat-headers=1:keyint=30) ;;
    *) echo "codec: h264 or h265" >&2; exit 2 ;;
esac
exec ffmpeg -hide_banner -loglevel warning -re -f lavfi -i "testsrc2=size=1280x720:rate=30" \
    -pix_fmt yuv420p "${enc[@]}" -b:v 4M -f rtp -payload_type 96 "rtp://$host:$port?pkt_size=1400"

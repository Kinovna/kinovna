#!/usr/bin/env bash
# Generates short test media (server specification 5.23). No real media in the repository.
# Usage: server/tests/gen-media.sh [target directory] [length in s]
set -euo pipefail

OUT="${1:-$(dirname "$0")/media}"
DUR="${2:-10}"
FFMPEG="${FFMPEG:-ffmpeg}"
mkdir -p "$OUT"

ff() { "$FFMPEG" -hide_banner -loglevel error -y "$@"; }

VIDEO=(-f lavfi -i "testsrc2=size=1280x720:rate=24:duration=$DUR")
VIDEO_4K=(-f lavfi -i "testsrc2=size=3840x1600:rate=24000/1001:duration=$DUR")
AUDIO_51=(-f lavfi -i "sine=frequency=440:duration=$DUR:sample_rate=48000")
STEREO=(-f lavfi -i "sine=frequency=880:duration=$DUR:sample_rate=48000")

# CP1250 SRT with Czech characters
# (raw bytes, so the script does not need iconv): "Příliš žluťoučký kůň úpěl ďábelské ódy.", "Šťastný nový rok!"
printf '1\x0d\x0a00:00:01,000 --> 00:00:04,000\x0d\x0aP\xf8\xedli\x9a \x9elu\x9dou\xe8k\xfd k\xf9\xf2 \xfap\xecl \xef\xe1belsk\xe9 \xf3dy.\x0d\x0a\x0d\x0a2\x0d\x0a00:00:05,000 --> 00:00:08,000\x0d\x0a\x8a\x9dastn\xfd nov\xfd rok!\x0d\x0a' \
  > "$OUT/titulky.cp1250.srt"
cat > "$OUT/titulky.ass" <<'ASS'
[Script Info]
ScriptType: v4.00+

[V4+ Styles]
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding
Style: Default,Arial,20,&H00FFFFFF,&H000000FF,&H00000000,&H00000000,0,0,0,0,100,100,0,0,1,2,2,2,10,10,10,1

[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
Dialogue: 0,0:00:01.00,0:00:04.00,Default,,0,0,0,,Ahoj světe
ASS

# H.264 / AAC MP4
ff "${VIDEO[@]}" "${STEREO[@]}" -map 0:v -map 1:a -c:v libx264 -preset ultrafast -pix_fmt yuv420p \
  -c:a aac -b:a 128k -metadata:s:a:0 language=eng -movflags +faststart "$OUT/h264_aac.mp4"

# HEVC 10-bit / EAC3 5.1 MKV, Czech and English track, SRT subtitles
ff "${VIDEO[@]}" "${AUDIO_51[@]}" "${STEREO[@]}" -i "$OUT/titulky.ass" \
  -map 0:v -map 1:a -map 2:a -map 3:s \
  -c:v libx265 -preset ultrafast -pix_fmt yuv420p10le -x265-params log-level=error \
  -c:a:0 eac3 -ac:a:0 6 -b:a:0 640k -c:a:1 aac -b:a:1 128k -c:s ass \
  -metadata:s:a:0 language=cze -metadata:s:a:0 title="Český dabing" \
  -metadata:s:a:1 language=eng -metadata:s:a:1 title="Commentary" \
  -metadata:s:s:0 language=cze -disposition:a:0 default \
  "$OUT/hevc10_eac3.mkv"

# HEVC with HDR10 metadata (PQ, BT.2020, mastering display, MaxCLL)
ff "${VIDEO_4K[@]}" "${STEREO[@]}" -map 0:v -map 1:a \
  -c:v libx265 -preset ultrafast -pix_fmt yuv420p10le \
  -x265-params "log-level=error:hdr-opt=1:repeat-headers=1:colorprim=bt2020:transfer=smpte2084:colormatrix=bt2020nc:master-display=G(13250,34500)B(7500,3000)R(34000,16000)WP(15635,16450)L(10000000,1):max-cll=1000,400" \
  -c:a aac "$OUT/hevc_hdr10.mkv"

# DTS 5.1 in MKV
ff "${VIDEO[@]}" "${AUDIO_51[@]}" -map 0:v -map 1:a -c:v libx264 -preset ultrafast \
  -c:a dca -strict -2 -ac 6 -metadata:s:a:0 language=eng "$OUT/h264_dts.mkv"

# TrueHD in MKV
ff "${VIDEO[@]}" "${AUDIO_51[@]}" -map 0:v -map 1:a -c:v libx264 -preset ultrafast \
  -c:a truehd -strict -2 -ac 6 "$OUT/h264_truehd.mkv"

# SRT (CP1250) and ASS subtitles as embedded tracks, forced + SDH flags
ff "${VIDEO[@]}" -sub_charenc CP1250 -i "$OUT/titulky.cp1250.srt" -i "$OUT/titulky.ass" \
  -map 0:v -map 1:s -map 2:s -c:v libx264 -preset ultrafast -c:s:0 srt -c:s:1 ass \
  -metadata:s:s:0 language=cze -metadata:s:s:0 title="Forced" -disposition:s:0 forced \
  -metadata:s:s:1 language=eng -metadata:s:s:1 title="English SDH" -disposition:s:1 hearing_impaired \
  "$OUT/h264_subs.mkv"

# AVI / MPEG-4 Part 2
ff "${VIDEO[@]}" "${STEREO[@]}" -map 0:v -map 1:a -c:v mpeg4 -q:v 5 -c:a mp3 "$OUT/mpeg4.avi" 2>/dev/null \
  || ff "${VIDEO[@]}" "${STEREO[@]}" -map 0:v -map 1:a -c:v mpeg4 -q:v 5 -c:a ac3 "$OUT/mpeg4.avi"

echo "Done: $OUT"
ls -la "$OUT"

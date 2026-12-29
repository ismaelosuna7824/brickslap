#!/bin/sh
# Renders brickslap.mp4 from the 3D scene, the titles and the soundtrack.
#
# Needs `blood` and `ffmpeg` on PATH, a checkout of https://github.com/anomalyco/bloodshot (v0.1.0)
# that has run its setup, in $BLOODSHOT, and the art described in README.md, in $BRICKSLAP_ART.
set -e
here=$(cd "$(dirname "$0")" && pwd)
out="$here/../target/film"
mkdir -p "$out"

if [ -z "$SKIP_SCENE" ]; then
  cp "$here/scene/brickslap.blood" "$BLOODSHOT/src/examples/flagship/"
  (cd "$BLOODSHOT" && ./scripts/bloodshot build brickslap && ./target/brickslap --no-verify --no-audio --crf 8 --render "$out/scene.mp4")
fi

cd "$here/overlay"
blood build promo.titles.main -o "$out/titles.exe"
blood build promo.sound.main -o "$out/sound.exe"
"$out/sound.exe" "$out/sound.wav"

# The scene's film stock turns the app's blue to violet, so the close-ups are turned back.
# The titles are premultiplied, so they are added to what their alpha leaves of the scene.
# A blurred copy only adds light: that is their glow.
"$out/titles.exe" | ffmpeg -v error -y -i "$out/scene.mp4" -f rawvideo -pix_fmt rgba -s 1920x1080 -r 60 -i - -i "$out/sound.wav" -filter_complex "
  [0]hue=h=-13:s=1.35:enable='between(t,15,23.99)',format=gbrp[scene];
  [1]split=3[a][b][c];
  [a]alphaextract,negate,format=gbrp[hole];
  [b]format=gbrp[ink];
  [c]format=gbrp,gblur=sigma=22:steps=2[glow];
  [scene][hole]blend=all_mode=multiply[held];
  [held][ink]blend=all_mode=addition[lit];
  [lit][glow]blend=all_mode=screen:all_opacity=0.6,noise=alls=3:allf=t,scale=out_color_matrix=bt709:out_range=tv,format=yuv420p[v]" \
  -map "[v]" -map 2:a -colorspace bt709 -color_primaries bt709 -color_trc bt709 \
  -c:v libx264 -preset slow -crf 23 -c:a aac -b:a 192k -shortest -movflags +faststart "$out/brickslap.mp4"

# The Brickslap film

The source of a 40 second film written in [Blood](https://blood-lang.org). The rendered video is not in the repository.

- `scene/brickslap.blood`: the room, the brick and the close-ups of the app, path traced by [Bloodshot](https://github.com/anomalyco/bloodshot) 0.1.0.
- `overlay/titles.blood`: subtitles, titles, figures and the end card.
- `overlay/sound.blood`: the soundtrack, synthesised with `audio.sfx`.
- `overlay/script.blood`: the lines and the times the three share.
- `overlay/type.blood`: letter outlines from Bricolage Grotesque ([OFL](OFL.txt)).
- `overlay/labels.blood`: the stickers on the grey bricks. Run `blood run promo.labels.main -- FOLDER` in `overlay/`.

`render.sh` puts it together. It needs a folder of art with the six labels and six screenshots of the app at 1100×760 points: `explorer`, `files`, `cleanup-on`, `cleanup-off`, `services` and `update`, all `.png`. The ones in the film are the real app with demo data.

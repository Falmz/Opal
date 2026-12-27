# Opal · Film and banner

[Download the 30-second Opal film (MP4, 10 MB)](https://raw.githubusercontent.com/Falmz/smooth/main/docs/images/opal.mp4) or [view the looping banner](../docs/images/banner.webp). Both previews are silent.

Opal paints its own views with `Opal.exe --render layers`. The scene renderer in `src/stage.py` places them on glass.

## Building it

On Windows, install Git Bash, Python with `numpy scipy pillow moderngl playwright`, FFmpeg with libx264 and libwebp_anim, and Chrome. The renderer uses OpenGL 4.3. Set `FILM_BROWSER=msedge` to use Edge. Run these commands in Git Bash from the repository root to regenerate the two silent previews.

```sh
cargo build --release --locked -p smooth-shell
sh film/build.sh --web
```

Set `OPAL_EXE` to use an existing Opal binary. The default is `target/release/Opal.exe`.

### Optional full export

The original soundtrack workflow also requires `soundfile` and a local, licensed `film/audio/kv-pool.mp3`.

```sh
cargo build --release
sh film/build.sh
```

The full exports are `film/out/opal-hd.mp4` and `film/out/opal-4k.mp4`. To preview individual shots or a sequence, run the following commands.

```sh
python film/src/still.py a.png 960 2 1.0 b4.2 b17        # single frames; b4.2 is the beat 4.2
python film/src/proxy.py a.mp4 1280 6 b16 b28 film/audio/master.wav
```

## Where things are

- `src/film.py`: the shots, from the first to the last. Times are beats of the music, 129 to the minute.
- `src/stage.py`: the camera, the glass, the words, light and exposure. Movement uses the springs of `crates/motion`.
- `src/silk.glsl`: the wallpapers.
- `src/sound.py`: clicks, pops and air, all made from noise and sines. `src/music.py` edits the music.
- `win/w.html`: the made-up windows.

## What is staged

The views are the real ones with made-up data. The camera, the light, the colour that spreads in a ring and the way the islands
pour out of the pill are the film's. The windows, their owners and the messages do not exist.

## Music credits for the optional full export

"Pool" by KV | https://www.youtube.com/c/KVmusicprod
Royalty Free Music by https://www.free-stock-music.com/kv-pool.html
Creative Commons Attribution 4.0 International (CC BY 4.0), https://creativecommons.org/licenses/by/4.0/

Shortened: bars 7–15, 30–33 and 70 to the end. The credit has to go wherever the film goes.

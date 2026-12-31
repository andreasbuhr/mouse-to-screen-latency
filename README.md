# Mouse-to-screen latency

Measures how long a computer takes from moving the mouse to showing the moved
cursor. All it needs is a webcam and a browser: <https://andreasbuhr.github.io/mouse-to-screen-latency/>

Hold the webcam so that it sees the screen and the mouse, put the cursor into the
black box and swing the mouse left and right. After a few seconds the page shows the
delay, and from then on it measures the last 10 seconds again every second.
There is nothing to install and nothing to set.

Why this number is interesting: [Dan Luu, Computer latency: 1977-2017](https://danluu.com/input-lag/).

**Status:** works with artificial webcam films, both in the tests and in Chrome.
A first try with a real webcam, on Windows with Firefox, gave 29 ms ± 2 ms. That
is a single result from an early version, and nothing has confirmed it
independently yet.

## How it works

1. **Box.** Four coloured squares around the black box tell where the screen is
   in the camera picture. The upper two are magenta and the lower two green, so
   the page also knows how the camera is turned. In a dim room a webcam
   overexposes the screen and sees bright colours as white, so the page dims the
   squares until their colours are visible.
2. **Cursor.** In the box, the cursor of the operating system becomes a white
   disc. It is a real cursor (CSS `cursor: url(...)`), not something drawn by
   the page, so the browser does not add its own delay. The page computes a
   straight view of the box, in which it stays in place even if the camera
   moves. Everything that does not change there is subtracted; the centre of what
   is left is the cursor.
3. **Mouse.** The camera may be held in a hand, so the page first finds out how
   the desk around the mouse moves in the picture, and subtracts that. It does
   not know what the mouse looks like. It cuts up to ten small patches out of
   places that move on the desk, follows all of them by normalised
   cross-correlation, and uses the one whose movement fits the cursor best. That
   can be the mouse or the hand on it.
4. **Shift.** The speeds of mouse and cursor are compared for shifts from
   -100 ms to 500 ms. The shift with the highest correlation is the delay. Using
   speeds instead of positions makes pointer acceleration harmless.

The camera picture on the page shows all of this. White frames mark what stands
still, the box and the part of the desk around the mouse. The blue circle marks
the cursor and the orange square the mouse.

Both movements come from the same pictures, so the delay of the webcam cancels
out. A webcam with 30 pictures per second is enough for a precision far below
33 ms, because hundreds of pictures go into each result.

## Privacy

The page never connects to a server after it is loaded. Its content security
policy says `connect-src 'none'`, so the browser enforces this. The WebAssembly
module is embedded in a script file for that reason. The only thing stored is
which camera saw the squares last, in the local storage of the browser.

## Accuracy

The crate `sim` renders webcam films with a known delay. They include a camera
that shakes in a hand, motion blur, noise, glare, perspective, pointer
acceleration and a display with 60 pictures per second. In these films the final
result is at most 1 ms off with a camera on a stand and at most 2 ms with a
camera in a hand, except for one effect:

**Rolling shutter.** Most webcams read their picture row by row, which takes up
to one picture interval. If the mouse is lower in the picture than the box, it
is filmed later, and the delay comes out too long: by 13 ms in an artificial
film with 25 ms from the first to the last row. The page shows an upper limit
for this error. It almost disappears when the webcam is turned on its side, so
that box and mouse are next to each other in its picture.

A display also shows each picture for a while. The result refers to the middle
of that time. If webcam and display run in step, the result can move by up to
half a display interval.

| Artificial film | True delay | Measured |
| --- | --- | --- |
| standard, 80 ms | 80 ms | 79.9 ms |
| 20 ms | 20 ms | 20.3 ms |
| 45 ms | 45 ms | 45.4 ms |
| 150 ms | 150 ms | 150.1 ms |
| fingertips only | 80 ms | 79.9 ms |
| 60 fps camera | 80 ms | 79.6 ms |
| 15 fps, dark room | 80 ms | 80.3 ms |
| long exposure | 80 ms | 80.0 ms |
| overexposed screen | 80 ms | 79.0 ms |
| dim screen | 80 ms | 80.0 ms |
| strong acceleration | 80 ms | 79.7 ms |
| no acceleration | 80 ms | 79.6 ms |
| camera at the side | 80 ms | 80.2 ms |
| small and slow | 80 ms | 79.8 ms |
| wide and fast | 80 ms | 80.1 ms |
| another screen | 80 ms | 80.0 ms |
| 144 Hz display | 30 ms | 29.9 ms |
| rolling shutter 25 ms | 80 ms | 93.2 ms |
| rolling, camera turned | 80 ms | 77.2 ms |
| camera turned | 80 ms | 79.8 ms |
| 1280 x 720 | 80 ms | 80.0 ms |
| laptop in a dim room | 80 ms | 79.9 ms |
| dazzling laptop | 80 ms | 80.0 ms |
| in the hand | 80 ms | 79.3 ms |
| in the hand, 20 ms | 20 ms | 18.9 ms |
| in the hand, plain desk | 80 ms | 78.3 ms |
| in a shaky hand | 80 ms | 78.7 ms |
| in the hand, 60 fps | 80 ms | 79.6 ms |
| in the hand, 2 screens | 80 ms | 79.0 ms |
| swaying body | 80 ms | 79.0 ms |
| hand, small and slow | 80 ms | 78.6 ms |
| hand, unrelated | – | no result, as it should be |
| hand, mouse rests | – | no result, as it should be |
| unrelated movement | – | no result, as it should be |
| mouse stands still | – | no result, as it should be |

## Development

Rust is all you need, on every operating system:

```
cargo test             # tracker against artificial films, takes minutes
cargo xtask serve      # builds dist/ and serves it on http://localhost:8080
cargo run --release --bin accuracy    # the table above
```

`node e2e/run.mjs` runs the finished page in Chrome with an artificial film as
the webcam. It needs Playwright and ffmpeg.

| Directory | Content |
| --- | --- |
| `crates/tracker` | The measurement. Knows nothing about browsers. |
| `crates/sim` | Artificial webcam, accuracy tests. |
| `crates/app` | The page: camera, texts, drawing. |
| `web` | HTML, CSS and a few lines that start the WebAssembly module. |
| `xtask` | Build tool and local web server. |

Every push to `main` is tested and published on GitHub Pages.

## Next steps

- Try the version for handheld webcams on real desks, on Windows and macOS.
  Likely to need tuning: colour thresholds in `markers.rs` with badly calibrated
  webcams, `MIN_CONTRAST` in `cursor.rs`, `MIN_SIMILARITY` in
  `mouse.rs`.
- Compare with a high-speed camera, to confirm the numbers independently.
- Shorten the exposure time through the camera API where the browser allows it.
- Check that the graphics hardware still draws the large cursor itself. If a
  system falls back to drawing it in software, the delay grows.

Written by Andreas Buhr.

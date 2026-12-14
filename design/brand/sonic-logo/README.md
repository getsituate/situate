# Situate sonic logo

[Watch both versions](../reference/sound/index.html#sonic-logo) · [Sonic identity](../docs/sonic-identity.md) · [Credits and reuse](../docs/provenance.md#sound-recordings)

The tangerine dot lands on **e, a, u, i** to **D5, A4, B4, G4**. The quick step from a to u sets up the longer jump home. As the last chord rings out, the dashed trail fades and the complete wordmark stays still.

## Choose a master

| Background    | Lettering  | Transparent overlay          | Finished end card             |
| ------------- | ---------- | ---------------------------- | ----------------------------- |
| Light footage | Ink        | [on-light.mov](on-light.mov) | [On warm white](on-light.mp4) |
| Dark footage  | Warm white | [on-dark.mov](on-dark.mov)   | [On ink](on-dark.mp4)         |

- **Over footage:** use the MOV (QuickTime Animation, lossless ARGB). Import as straight alpha, not premultiplied. Check the lettering and the entire flight path against the moving shot. If the dot disappears or the letters lose contrast, cut to the solid end card instead.
- **On a solid background:** use the MP4 (H.264 with AAC audio). For a silent film, mute the track. For a static treatment, use the [corresponding wordmark](../docs/illustration.md#wordmark).
- **Audio only:** use [situate.wav](situate.wav), stereo 48 kHz, 24-bit PCM, 163,200 samples per channel. Both MOVs already contain this recording. If mixing from the WAV, mute the embedded track and align the start of the files, not the first audible note.

Reserve **3.4 seconds** at the end of the cut. For a 15-second film, start the clip at 11.6 seconds and let the preceding music clear by the first landing at 12.15 seconds. Keep the four notes together at their original pitch and speed. Extend the final still if needed, rather than slowing the jumps or looping the sound.

## Synchronization

All films are 1920 × 1080 at exactly 60 fps. Count frames from 0 to 203. Each frame spans 800 audio samples per channel. The lead starts a few milliseconds before each landing so the attack has time to develop. Keep those offsets when moving to another frame rate: preserve elapsed time and use the nearest picture frame.

| Letter | Note (MIDI) | Lead starts | Contact frame | Contact time | Sample at contact |
| ------ | ----------- | ----------: | ------------: | -----------: | ----------------: |
| e      | D5 (74)     |     0.546 s |            33 |      0.550 s |            26,400 |
| a      | A4 (69)     |     0.995 s |            60 |      1.000 s |            48,000 |
| u      | B4 (71)     |     1.214 s |            73 |      1.217 s |            58,400 |
| i      | G4 (67)     |     1.674 s |           101 |      1.683 s |            80,800 |

Use the frame numbers for exact timing. From frame 101 the dot stays in its original position. From frame 138 (2.300 s) through the end, hold the unaltered wordmark without the trail.

## Rebuilding the motion

Use the [ink](../assets/wordmark.svg) or [light](../assets/wordmark-light.svg) paths in a `-69.5 -64.5 304 171` viewBox. Separate the dot from the lettering. Set the dot's pivot at (31, 6). Draw the lettering first, the trail next and the dot last.

Start the first arc at frame −9, at (224, −11). Render from frame 0. Each landing starts the next arc.

| End frame | Pivot at landing (x, y) | Height above chord | Peak rotation |
| --------: | ----------------------- | -----------------: | ------------: |
|        33 | 147, 6.20               |               23.5 |          +33° |
|        60 | 98.6, 7.37              |                 26 |          −22° |
|        73 | 82, 8.03                |                8.1 |          +12° |
|       101 | 31, 6                   |               27.7 |          −30° |

For each arc, let `q` run from 0 to 1 in proportion to elapsed frames. Interpolate the pivot linearly, then subtract `4 × height × q × (1 − q)` from y. Multiply the peak rotation by `sin(πq)^1.25`. Positive angles turn clockwise.

Use a smooth step for each fade or ease below: for progress `p` clamped to 0–1, use `p²(3 − 2p)`.

- Fade the letters in over frames 0–18. Ease them up from 2.3 units below their resting position over frames 0–23. Fade the dot in over frames 0–9.
- Divide each arc into equal lengths, rounding the arc length divided by 5.45 to the nearest whole number of divisions. Stroke 24%–69% of each division in tangerine, width 0.82, with round caps.
- Let `t` be the fractional frame when the dot crosses a dash's midpoint. Fade that dash in from `t + 0.25` to `t + 3.1`. On the entry arc, scale peak opacity from 0 to 48% as midpoint progress increases from 0.26 to 0.88. Fade each entry dash out from `t + 4` to `t + 23`.
- On the other arcs, use 76% peak opacity. Start each fade-out at frame `100 + (t − 33) × 0.274` and finish it 19 frames later.

Compare the four contacts and the final hold against the transparent master. The two versions differ only in letter color.

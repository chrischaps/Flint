# Fresh pad input in each fixed step: measured, not built (#1821, 2026-11-29)

#1821 (epic #1818, the backcountry skiing prototype) asked for each fixed step
to read the pad as of its own time, from the rhythm package's 1 kHz capture,
moved into the kernel. Its first step was to measure, and build only if the
difference could be felt. **It can't, so nothing was built.** Reading the pad
at each step's own time makes a stick change *later* on screen. Anchored on
the frame's tick, it ties today's latency. The latency worth having is in how
often the pad is read (#1847).

## How it was measured

`crates/flint-runtime/tests/step_input_delay.rs` is a model on the real
`GameClock`. Frames tick at 30, 60 or 144 Hz with half a millisecond of
jitter, and the clock's accumulator hands out the 60 Hz steps. A frame's
steps all run at its start, as `tick_fixed_steps` runs them, and nothing
interpolates between steps, so a frame shows its last step. A stick changes
20,000 times, every 40 to 160 ms. The input path learns of a change in one
of two ways:

- **XInput:** at gilrs's next read. On Windows, Flint's gilrs is on XInput
  (ADR 0011), and gilrs-core 0.6.7's backend reads the pads on its own
  thread, sleeping 10 ms between reads (`EVENT_THREAD_SLEEP_TIME`). Both the
  frame's poll and the rhythm capture's 1 kHz poll drain that thread.
- **Stamped:** within a millisecond. This is the best a 1 kHz capture could
  do with a backend that stamps each change, such as evdev.

A frame is shown one frame after its tick. The pad's own USB report interval
is the same in every row, and is left out. Three samplings:

- **Frame** (today): every step reads the state polled at the tick.
- **Step** (the ticket): each step reads the newest sample at or before its
  own end on the wall clock. A step's end lags the tick by the accumulator's
  remainder, up to one step.
- **Anchored:** the frame's last step reads the tick's state, and each step
  before it reads the state one step's length earlier.

`cargo test -p flint-runtime --test step_input_delay -- --nocapture` prints
the table. The test holds its two claims: a step sampled at its own time
never shows a change sooner, and an anchored step shows it exactly when the
frame-sampled one does.

## What it found

The **Screen** columns run from the change to the frame shown. The **step**
columns run from the change to the end of the first step that used it;
negative means the step covered time before the stick moved. **Early** is
how often that happens.

| Frame Hz | Read | Sampling | Screen mean | p95 | max | Step mean | min | Early |
|---|---|---|---|---|---|---|---|---|
| 30 | XInput | Frame | 55.0 | 70.8 | 76.6 | -3.5 | -32.8 | 61% |
| 30 | XInput | Step | 62.2 | 80.1 | 90.1 | 12.0 | 0.3 | 0% |
| 30 | XInput | Anchored | 55.0 | 70.8 | 76.6 | 4.8 | -15.4 | 26% |
| 30 | Stamped | Frame | 50.4 | 65.5 | 67.9 | -8.1 | -32.9 | 74% |
| 30 | Stamped | Step | 59.1 | 76.5 | 84.2 | 8.9 | 0.0 | 0% |
| 60 | XInput | Frame | 30.1 | 39.6 | 56.0 | 4.8 | -16.0 | 26% |
| 60 | XInput | Step | 37.2 | 49.2 | 56.8 | 12.0 | 0.3 | 0% |
| 60 | Stamped | Frame | 25.6 | 33.1 | 49.9 | 0.3 | -16.0 | 48% |
| 60 | Stamped | Step | 34.0 | 45.3 | 50.5 | 8.9 | 0.0 | 0% |
| 144 | XInput | Frame | 20.5 | 31.1 | 37.8 | 9.8 | -6.3 | 5% |
| 144 | XInput | Step | 22.5 | 32.0 | 37.8 | 12.0 | 0.3 | 0% |
| 144 | Stamped | Frame | 16.1 | 26.2 | 29.6 | 5.3 | -6.8 | 18% |
| 144 | Stamped | Step | 19.3 | 27.7 | 31.5 | 8.8 | 0.0 | 0% |

At 60 and 144 Hz, Anchored is the same as Frame to the decimal (the test
prints every row).

1. **A step sampled at its own time is later on screen**: by 7 to 8 ms at 60
   Hz, 2 to 3 ms at 144 Hz and 7 to 9 ms at 30 Hz. Every step of a frame runs
   at the tick, and a step's time is behind the tick. So a change in that gap
   waits a frame for the next step, though the frame-sampled path would have
   used it now.
2. **Anchored on the tick, the frame shows a change exactly when it does
   today.** Only where the change lands inside the frame moves: at 30 Hz,
   early use falls from 61% to 26%. At 60 and 144 Hz nothing moves, because
   a frame there runs one step or none, and a single step is anchored to the
   tick.
3. **"Early" is the fixed step's own lag, not a frame-rate fault.** Even at
   60 Hz, with one step a frame, 26 to 48% of changes reach a step whose end
   lies before the change, by up to one step (16 ms). That's the price of
   physics running behind the clock, whichever way the pad is sampled. On
   average, frame-sampled steps meet a change within 10 ms either side of
   when it happened.
4. **The read is the lever.** Reading at once instead of every 10 ms saves
   4.5 ms of mean latency at every frame rate (60 Hz: 30.1 to 25.6 ms;
   144 Hz: 20.5 to 16.1 ms). That's more than any sampling gives. On Windows,
   the 1 kHz capture doesn't get it either: it drains gilrs's 10 ms thread.
   Filed as #1847 (read XInput at the frame's poll) and #1848 (the rhythm
   capture's stamps sit on the same 10 ms grid). #1847 measured the read at
   10.4 ms here (a change waits 5.2 ms for it) and built the frame's own read.

## So

- `FixedCtx::input` stays the frame's `InputState`, and the capture stays
  the rhythm package's. The vehicle book's line ("a key pressed on a 1/30 s
  frame drives both of that frame's steps") is still true. At 60 Hz and
  above, frames rarely run two steps.
- A game that wants a press placed inside a multi-step frame (a 30 Hz device,
  a hitch) wouldn't need the capture thread. gilrs stamps every event
  (`Event::time`) and the frame's poll drains them, so the anchored rule could
  be built from those stamps. Its gain is the 30 Hz row's placement, not
  latency. It isn't filed: nothing in #1818 runs at 30 Hz.

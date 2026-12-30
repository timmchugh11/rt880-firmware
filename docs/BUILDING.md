# Building

You need [Rust through rustup](https://rustup.rs), Python 3, and two packages of its: `pip install pyelftools capstone`. The pinned Rust installs itself (`rust-toolchain.toml`). On Windows without Visual Studio's C libraries, rustup's
`x86_64-pc-windows-gnu` host works.

```sh
git clone https://github.com/timmchugh11/rt880-firmware firmware
cd firmware
python tools/build.py --quick              # dist/rt880-ui-v0.109-receive-only-slot.bin
```

That is the firmware. Ferrite's libraries are fetched from its own repository, at its release v0.9.20 (a6859551).

| Flag | |
|---|---|
| (none) | Receive only |
| `--transmit` | It can transmit. Not released: read [VALIDATION.md](VALIDATION.md) first |
| `--diag` | The cable's whole DEBUG message ([TOOLS.md](TOOLS.md)): for development and the bench |
| `--bench` | An image for a test bench: keyed over the cable, with the power stage held off |
| `--quick` | Without the tests |

## The same file each time

The same source gives the same bytes, in any folder. `build.py` prints the file's SHA-256; a release's `SHA256SUMS.txt` has it, and `BUILD.md` beside it the commit it was built from.

## The tests

They check the firmware against RT880 Console's and Ferrite's own code, which have to be beside it, in folders of these names. `python tools/test_flash.py`, the installer's own, needs neither, nor does `python tools/test_picture.py` (it needs `pip install pillow`).

```
somewhere/
  firmware/     this repository
  console/      RT880 Console
  ferrite/      Ferrite v0.9.20 (a6859551) with Console's patches/ferrite-radio-rt880.patch
```

```sh
git clone https://github.com/timmchugh11/rt880-console-app console
node console/tools/setup-ferrite.mjs                   # makes ferrite/
```

```sh
cd firmware/linktest
cargo test                                             # the build that transmits: every test
cargo test --no-default-features --test rxonly --test sends   # the receive-only one: nothing transmits
SOAK=10 cargo test --test soak                         # the long random use, ten times as long; SOAK_PART=3/10 too runs the third tenth of it, so that ten can run side by side
```

`python tools/build.py` runs both, and then builds.

## The simulator

`cargo sim` opens the radio's screen in a window. `cargo sim serve` lets Console talk to it. It keeps its memory in `rt880-spi.bin`; delete that for a new radio.

| PC | RT-880 |
|---|---|
| 0-9 | digits |
| Enter or M | MENU |
| Esc or Backspace | EXIT |
| Up, Down | UP, DOWN |
| S | \* |
| H | # |
| Space | PTT |
| F1, F2 | SIDE1, SIDE2 |
| A | ALARM |

Hold a key 0.5 s for its long press.

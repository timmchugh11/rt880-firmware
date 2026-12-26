# ferrite-ui for the RT-880

Ferrite's drawing crate at the commit Cargo.toml pins, with one change: the pixels of three of its text fonts are on the SPI flash
instead of in the program. **Nothing here is written by hand but this file.** `tools/ferrite_ui.py` makes the rest from the clone
beside this repository; the change is in that script (the few lines it alters) and in `tools/ferrite_ui/textpix.rs`.
`tools/build.py` stops if this folder isn't what the script makes.

- To follow Ferrite: move the pin in Cargo.toml, `python tools/ferrite_ui.py`, build. It fits v0.9.17 and main of 24 December 2026
  (311d29e2). Where Ferrite has changed the lines it alters, it stops and names them.
- Why a copy: a text is drawn by Ferrite's own code from fonts it names itself, so there is no place outside to put another reader.
- How it draws, and what is drawn without the pixels: `src/textpix.rs`, and "Fonts" in docs/INTERNALS.md one folder up.
- linktest builds against Ferrite's own crate, not this one (its Cargo.toml says why). That this one draws the same pixels is what
  its own tests check.

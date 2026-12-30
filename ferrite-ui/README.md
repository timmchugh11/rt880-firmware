# ferrite-ui for the RT-880

**Only this README is edited here.** `tools/ferrite_ui.py` rebuilds everything else from the pinned Ferrite clone.
Three text fonts have their pixels on SPI flash (`tools/ferrite_ui/textpix.rs`). Each glyph keeps its original pixel
offset and two one-byte indices into shared horizontal and vertical measurements (`tools/ferrite_ui/glyph.rs`).
The generator creates `src/metrics.rs`. Each constructor checks every decoded measurement at compile time.
It also writes the DIG_26 constructor arguments to `dig26.in` so the app can repack those pixels with either
this crate or upstream Ferrite, without depending on the layout of private fields.
`tools/build.py` stops if this folder isn't what the script makes.

- To follow Ferrite: move the pin in Cargo.toml, `python tools/ferrite_ui.py`, build. Tested with v0.9.20.
  Where Ferrite has changed the lines it alters, it stops and names them.
- Why a copy: a text is drawn by Ferrite's own code from fonts it names itself, so there is no place outside to put another reader.
- How it draws, and what is drawn without the pixels: `src/textpix.rs`, and "Fonts" in docs/INTERNALS.md one folder up.
- linktest builds against Ferrite's own crate, not this one (its Cargo.toml says why). That this one draws the same pixels is what
  its own tests check.

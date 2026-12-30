# Whose work this is

**rt880-ui is unofficial and independent.** It isn't made, approved or supported by the Ferrite project, by Radtel, or by anyone named here.

## Ferrite

Built from [Ferrite](https://ferritefw.dev) (https://github.com/FerriteFW/ferrite) by Alex Harvey and its contributors: its UI, core, app and
SI4732 libraries at its release v0.9.20 (commit a6859551), under the PolyForm Noncommercial License 1.0.0
(https://polyformproject.org/licenses/noncommercial/1.0.0).

Required Notice: Copyright 2026 Alex Harvey (https://ferritefw.dev)

They are unchanged but for one: `ferrite-ui/` here is Ferrite's own changed so that three fonts' pixels are read from the SPI flash and the letters' table is smaller.
`tools/ferrite_ui.py` makes it and says what differs. The same licence and notice.

The screens, the menus, the keys' rules, the cable's protocol and the look are Ferrite's design. "Ferrite" is that project's name: it is used here only to say
where this comes from.

## fagci

[fagci's rt880-fw](https://github.com/fagci/rt880-fw) is where most of what is known here of the RT-880's hardware comes from: its pins, clocks, display, the
receiver chip's register values, the calibration's layout, the way into the bootloader. Thank you.

## Others

- **nicFW** and **Radtel's stock firmware:** some of the hardware's behaviour was learned from how they drive it.
- **egzumer's UV-K5 firmware** (Apache-2.0): read for facts about the BK4819.
- **JetBrains Mono** (SIL OFL 1.1), and the Rust crates in the image: [THIRD-PARTY-LICENSES.md](THIRD-PARTY-LICENSES.md).

Which fact came from whom: [docs/HARDWARE.md](docs/HARDWARE.md), [docs/PROVENANCE.md](docs/PROVENANCE.md).

If something of yours is here and you want it credited otherwise, or taken out, open an issue.

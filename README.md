# OpenVB

A small audio mixer for Windows, written in Rust. Mix up to six sources (mics, single programs
or all PC sound) into up to four outputs.

![The simple view](docs/simple.png)

This is an early beta with very little testing on real PCs so far. If something breaks, open an
issue with a screenshot of the Advanced view.

There's no release yet. Build it with the steps below, or sign in to GitHub and take the `openvb`
file from the latest run on the [Actions](../../actions) page. Nothing to install. Windows may warn
that the publisher is unknown, because the file isn't signed. Settings save to `%APPDATA%\OpenVB\settings.json`.

## Using it

- **+** on the left adds a source: a mic, one program, or everything on the PC.
- **+** on the right adds an output. Click an output's name to rename it.
- The buttons on each source choose which outputs hear it.
- Drag faders and knobs, or scroll over them. Shift is finer. Double-click resets.
- **Programs** at the bottom sets the Windows volume of each program.
- **Advanced** shows tone knobs, gate, compressor ("Even"), pan, solo, mono, delay, mute hotkeys and stats.

  ![The advanced view](docs/advanced.png)

- The menu at the top right switches between Console, Channels and Compact.

A red line through an output button means that route would feed back, so it is off.

## Sending the mix to Discord, OBS or a game

Windows only lets a signed driver create a new microphone, so OpenVB doesn't add one.
Use a virtual cable such as VB-CABLE:

1. Set the "Chat mic" output to `CABLE Input`.
2. In Discord, choose `CABLE Output` as the microphone.

Capturing a program copies its sound; you still hear the original. To control what you hear
as well, make `CABLE Input` the default Windows output, then add `CABLE Output` as a source
and send it to Main. Use a second cable if you also need the chat mic.

## Crackling?

Turn on Advanced and set Delay to Safe. Sources and extra outputs also add a little buffer by
themselves after a dropout.

## Building

You need Rust 1.95 or newer.

`cargo build --release` on Windows. `build-windows.sh` cross-compiles from Linux.

Program capture needs Windows 10 version 2004 or newer.

## License

MIT. The font, IBM Plex Sans Condensed, is under the SIL Open Font License.

OpenVB is an independent project. It isn't made by or connected to VB-Audio, and shares no code
with Voicemeeter.

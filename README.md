# OpenVB

OpenVB is a free, open-source Voicemeeter alternative for Windows, written in Rust. It mixes up to eight sources (mics,
single programs, all PC sound, files, network) into up to eight outputs, with an EQ on each one and noise removal for
your mic.

[Website](https://ferrarogage.github.io/OpenVB/) · [Download](https://github.com/FerraroGage/OpenVB/releases/latest)

![The simple view](docs/simple.png)

If something breaks, open an issue with a screenshot of the Advanced view.

Download `OpenVB-...-setup.exe` from [Releases](../../releases) and run it. It installs just for you, so it
doesn't need an admin password. When there's a new version, an **Update** button appears at the top. To remove it, use Windows Settings, then Apps. Prefer not to install? Take the zip and run `openvb.exe` from anywhere.
Windows may warn that the publisher is unknown, because the file isn't signed. Settings save to
`%APPDATA%\OpenVB\settings.json`.

Closing the window leaves OpenVB running next to the clock. Right-click its icon there to quit, or change this in
Settings, under Windows.

## OpenVB and Voicemeeter

| | OpenVB | Voicemeeter |
|---|---|---|
| Price | Free | Donationware. Potato asks for an activation code |
| Source code | Open, MIT license | Closed |
| Inputs and outputs | Up to 8 and 8 | 3 and 3 (Standard), 5 and 5 (Banana), 8 and 8 (Potato) |
| Virtual devices | Borrows Steam's or VB-CABLE's | Installs its own |
| Capture one program | Yes, picked from a list | Send the program to a virtual input |
| Mic noise removal | Eight built in, one AI download | Potato |
| Recording and editing | Multitrack editor, MP3 and WAV | Banana and Potato record to a file |
| VBAN network audio | 16-bit stereo | Yes, with more formats |
| ASIO, MIDI, surround | No | Yes |
| Track record | New in December 2026 | Many years |

Pick Voicemeeter if you need ASIO, MIDI or its own virtual devices. Pick OpenVB if you want something open source with
the mic, EQ and mixer on one screen.

## Using it

- **Inputs** are mics. **Audio** is PC sound, programs and sound files. **Outputs** are where it all goes. **+** adds
  to a group. Click an output's name to rename it.
- Sources show the program's own icon, and PC sound shows icons of whatever is making noise right now.
- The buttons on each source choose which outputs hear it.
- Drag faders and knobs, or scroll over them. Shift is finer. Double-click resets.
- **Programs** at the bottom sets the Windows volume of each program.
- **EQ** on any channel opens the equalizer: named sliders, ready-made curves, a live picture of the sound, and a
  button to hold for hearing it without. Save your own curves.
- **Now playing** shows songs and videos from Spotify, browsers and other players. Pause, skip, jump around, and set
  the volume or EQ from there.
- **Advanced** shows tone knobs, noise removal, gate, compressor ("Even"), limiter, reverb, echo, pan,
  solo and mono on each source, and mono and recording on each output.
- A source's menu has **Fine-tune**: eight kinds of noise removal (or your own RNNoise
  model), center cut and karaoke, a level for each output, and timing for the effects. You can also
  record just that source.
- Sound files get play, pause, repeat and a bar to jump around. Saved presets show up in the top bar.
- Recordings are 24-bit WAV files in `Music\OpenVB`.

A red line through an output button means that route would feed back, so it is off.

![The advanced view](docs/advanced.png)

## Panels

The window is made of panels: Inputs, Audio, Outputs, Studio mic, EQ, AI tools, Now playing, Programs and the wire map.
Drag a tab to move its panel beside, above or behind another. Drag the gap between two to resize. The **+** beside the tabs
adds a panel there. Right-click a tab to float it or give those channels their own look. **Layout** has ready-made arrangements, and saves yours.

![The equalizer](docs/eq.png)

## Studio mic

- **Tune to my voice** listens to your room, then to you, and sets the noise removal, volume and EQ to match.
- **Hear myself** records six seconds and loops it to you alone, so you can hear each change as you make it. **Before**
  and **After** compare.
- Five ready-made sounds: Natural, Podcast, Radio, Gaming and Soft.
- Sliders for noise removal, even volume, auto level, warmth, S sounds and a gate.

## Sound presets

The **Sound presets** panel changes how everything sounds in one click: Everyday, Gaming, Music, Movies, Late night,
Voice chat, Streaming and Bass boost. They only touch tone and effects, never your devices, faders or routing, and
**Undo** puts things back. Save your own too.

## Widgets

The **Widgets** panel is a board of your own controls: volume, mute, meters, noise removal, sound presets, recording, now
playing and a clock. Press **Edit** to add, drag, resize, recolor or rename them.

## Editor

**Editor** at the top opens a multitrack recorder. Start from a template (podcast, voice-over, gameplay, singing and
more), save your own, or open any sound file.

![The editor](docs/editor.png)

- Each track records its own source, so your mic, a Discord guest and the game stay separate. Sing or talk along to
  what's already there and it lines up.
- Drag across a wave to select. **Split**, **Cut out**, copy, paste, trim the ends and drag the corners to fade.
- **Shorten pauses** trims long silences. **Match loudness** evens out clips. **Bleep** covers a word.
- Music gets quieter by itself while someone talks. Voice tracks have the same five sounds as the studio mic.
- Export MP3 or WAV at podcast or YouTube loudness, or one file per track. Markers copy out as YouTube chapters.
- Edits never change your recordings, and undo goes back 200 steps. Recordings save as they happen, so a crash doesn't
  lose them.

| Key | Does |
|---|---|
| Space | Play or stop |
| R | Record |
| S | Split |
| Delete, Shift+Delete | Remove and leave a gap, or close it |
| M | Marker |
| Ctrl+Z, Ctrl+Y | Undo, redo |
| Ctrl+scroll, Shift+scroll | Zoom, move |

Projects are in `Music\OpenVB\Projects`.

## AI tools

These are optional. Each one downloads when you ask, is checked against a known fingerprint, and runs on your PC.
Nothing you say is sent anywhere.

- **Studio noise removal** is [DPDFNet](https://github.com/ceva-ip/DPDFNet) by Ceva (Apache 2.0), at full 48 kHz.
- **Smart gate** is [Silero VAD](https://github.com/snakers4/silero-vad) (MIT). It opens your mic for speech only.
- They run on Microsoft's [ONNX Runtime](https://github.com/microsoft/onnxruntime) (MIT), which downloads with the first one.

## Settings

- **Looks**: four layouts (Console, Channels, Semi-compact, Compact), four light themes, five dark ones and an accent color. It follows Windows' light
  or dark mode unless you pick one. Save your own.
- **Presets**: save and load the whole mixer, or give one source a ready-made sound.
- **Windows**: make OpenVB the PC's speakers and mic, start with Windows, what the X button does, and updates.
- **Shortcuts**: mute or hold-to-talk keys that work inside any program.
- **Wiring**: connect left and right separately, any plug to any plug. Scroll on a wire to set its level.
- **Audio**: delay, dropouts and restarting the devices.

![The wiring page](docs/wiring.png)

## Connecting it to Windows

![Setup on first run](docs/setup.png)

The first time OpenVB opens, it asks which headset and mic you use and offers to send the PC's sound and
your mic through it. Close Voicemeeter first, since both want to be the default device. You can change this
later in Settings, under Windows.

Windows only lets a signed driver create a new speaker or microphone, so OpenVB borrows virtual devices
the PC already has:

- **Steam** installs virtual speakers and a virtual mic, which is enough for both. Steam's mic doesn't work
  on every PC. If friends can't hear you, add VB-CABLE.
- **[VB-CABLE](https://vb-audio.com/Cable/)** is a free virtual cable. OpenVB prefers it for the mic. Restart
  the PC after installing it, then turn the switches off and on.

OpenVB sets the Windows defaults, follows along when you plug in a headset, and puts your own devices
back when you quit. If it ever crashes, open it again or pick your speakers in Windows Sound settings.
Steam Remote Play uses the same virtual devices, so turn the switches off while you stream.

With neither, you can still add your mic and single programs. That copies their sound, so you also hear the
original.

## Network audio

Sources and outputs can be VBAN streams (16-bit stereo, port 6980), for sending sound to another PC or
phone. Windows will ask about the firewall the first time. Streams aren't encrypted, so keep them on a
network you trust.

## Not included

ASIO, external effect sends, MIDI control, surround sound, plug-ins and Voicemeeter's remote control
interface.

## Crackling?

Open Settings, then Audio, and pick Safe. Mics and extra outputs also add a little buffer by themselves
after a dropout.

## Building

You need Rust 1.95 or newer. Run `cargo build --release` on Windows. `build-windows.sh` cross-compiles
from Linux. The installer is the same program: rename
`openvb.exe` so its name contains "setup" and it installs itself. Capturing single programs needs Windows 10 version 2004 or newer.

## License

MIT. The extra noise models are described in `assets/noise/README.txt`. MP3 files are made with [LAME](https://lame.sourceforge.io)
(LGPL). The font, IBM Plex Sans
Condensed, is under the SIL Open Font License.

OpenVB is an independent project. It isn't made by or connected to VB-Audio, and shares no code with
Voicemeeter.

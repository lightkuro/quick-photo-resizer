# Quick Photo Resizer

A small, fast Windows app for resizing and cropping photos. One standalone
`.exe`, no installer, no console window.

- **Bulk resize** photos or whole folders (drag and drop, or pick them).
- **Exact pixel sizes**: fit inside a box, or hit an exact size by cropping, stretching or adding bars; or scale by percent.
- **Crop editor** with fixed shapes (1:1, 4:3, 16:9, your presets), exact
  pixel entry, rotate, flip, straighten by any angle, and optional empty space
  around the photo.
- **Presets** you can add, edit and reorder.
- **Right-click menu** in File Explorer: *Resize…*, *Crop…* and up to four
  pinned presets that run instantly without opening a window.
- Convert between JPEG, PNG, WebP, AVIF and more, set quality, cap the file
  size, keep or strip photo details (EXIF), and choose where and how results
  are named.

### File formats

| | Formats |
| --- | --- |
| Opens | JPEG, PNG, WebP, **HEIC/HEIF** (iPhone), AVIF, JPEG XL, GIF, BMP, TIFF, TGA, QOI, ICO, PNM, DDS, HDR, EXR, farbfeld |
| Opens through Windows codecs | Camera RAW (DNG, CR2, CR3, NEF, ARW, ORF, RW2, RAF, PEF, SRW) and JPEG XR, when Windows has a codec for them. RAW needs the free *Raw Image Extension* from the Microsoft Store. |
| Saves | Same as original, JPEG, PNG, WebP, AVIF, TIFF, BMP, GIF |

With "Same as original", formats the app can only open (HEIC, JPEG XL, RAW,
…) are saved as JPEG, or PNG when they have transparency. HEIC, AVIF and
JPEG XL decoding is built in and needs nothing installed. The Windows codec
path (RAW, and a second attempt for any file the built-in decoders reject)
has not been tested on a real PC yet.

## Install

Download `quick-photo-resizer.exe` from the
[latest build](../../actions/workflows/build.yml) (or a release) and put it
anywhere, for example `C:\Tools\QuickPhotoResizer\`. Double-click to run.

The `.exe` is not code-signed, so the first launch may show a "Windows
protected your PC" notice: choose **More info → Run anyway**.

To add the right-click menu, open **⋯ → Settings** and switch on
**Show “Quick Resize” when right-clicking photos**. It is registered for your
user only and needs no administrator rights. If you move the `.exe`, switch
the option off and on again.

> Windows 11 shows this menu under **Show more options** (or Shift + right-click).
> See [Windows 11 top-level menu](#windows-11-top-level-menu) to put it in the main menu.

## Using it

1. Drop photos or a folder on the window.
2. Pick a size from the preset menu, or just type the pixels you want.
3. Press **Resize**.

Click any photo to crop, rotate or flip it first. Everything less common
(file size limit, EXIF, where files are saved) is under **More options** and
**Settings** (the gear button, or **⋯ → Settings**). Point at any **(i)** for
an explanation, or see **⋯ → Help** for the essentials of this page inside
the app.

### The crop editor

| Tab | What it does | Applies to |
| --- | --- | --- |
| Crop | Shape, selection, rotate, flip, straighten, empty space | The photo on screen |
| Scale | The pixel size the result is saved at | All loaded photos |
| Presets | Applies a saved preset, as the right-click menu would | All loaded photos |

- Picking a shape takes the largest frame of that shape that fits the photo,
  so switching between shapes never shrinks the selection.
- **Allow empty space** lets the frame reach past the photo; the empty part
  is saved in the bar colour. **Whole photo** then fits the entire photo
  into the frame.
- The arrows above the photo (or ← and →) step through a batch.

### Right-click menus inside the app

| Right-click | Offers |
| --- | --- |
| A photo | Crop & rotate, rotate left/right, reset its changes, resize just that photo (with the current size or a pinned preset), show it or its resized copy in File Explorer, copy its path, remove it or all the others |
| The space around the photos | Add photos or a folder, reset all crops, clear the list, Presets, Settings, Help |
| The picture in the crop editor | Rotate, flip, fill the photo, allow empty space, reset, previous/next photo, Done, Cancel |

### Size modes

| Mode | Result |
| --- | --- |
| Fit | Fits inside the box, keeps proportions. Leave one side empty to set only width or height. |
| Crop | Exactly the size you typed; edges are trimmed from the centre. |
| Stretch | Exactly the size you typed; proportions may change. |
| Bars | Exactly the size you typed; the whole photo is kept and the empty space is filled with black, white or transparent bars. |
| Percent | Scales by a percentage (the **px / %** switch). |
| Crop to shape *(presets)* | Trims to a ratio such as 16:9 without scaling. |
| Keep original size *(presets)* | No resizing: useful to only convert or compress. |

### Where photos are saved

By default nothing is overwritten:

| You added | Saved as |
| --- | --- |
| Single photos | Next to the original: `IMG_2041_1920x1280.jpg` |
| A folder `Trip` | A new folder beside it: `Trip_resized\IMG_2041.jpg` |

Both can be changed in Settings to a subfolder, a folder you choose, or
replacing the originals. The file name pattern accepts `{name}`, `{w}`, `{h}`
and `{preset}`. If a file already exists you can keep both, replace it or skip.

### Command line

```
quick-photo-resizer [photos or folders…]      Open the window
quick-photo-resizer --crop <photo>            Crop one photo
quick-photo-resizer --preset <id> <paths…>    Apply a saved preset, no window
quick-photo-resizer --register                Add the right-click menu
quick-photo-resizer --unregister              Remove it
```

Preset ids are in the settings file.

### Updates

**Settings → Updates → Check for Updates** downloads a newer release and
replaces the `.exe` in place; settings and presets are kept. Nothing is
contacted until you press the button. Releases must carry the bare
`quick-photo-resizer.exe` file (the release workflow attaches it), so the
first in-app update is to a release made after `v0.1.0-beta.1`.

To publish a version, change `version` in `Cargo.toml` and merge that into
`main`. The workflow sees a version with no release yet, builds it, creates
the tag `v<version>` and publishes the release. A version with a suffix
(`0.1.0-beta.2`) becomes a pre-release. Merges that leave the version alone
only build and test.

Pushing a `v*` tag by hand still publishes too, as long as it matches the
version; a mismatch is refused, because the updater compares the two.

### Settings file

Settings live in `%APPDATA%\QuickPhotoResizer\config.json`. For a portable
setup, put a file named `quick-photo-resizer.json` next to the `.exe` and it
is used instead.

## Windows 11 top-level menu

Windows 11 only lists third-party entries in its main right-click menu when
they come from a signed package. The pieces for that are included but
optional, and **have not been tested on a real Windows 11 machine yet**:

- `shellext/`: a small shell extension (`qpr_shellext.dll`).
- `packaging/win11/`: the package manifest and install scripts.

With the [Windows SDK](https://developer.microsoft.com/windows/downloads/windows-sdk/)
installed, from an elevated PowerShell:

```powershell
cargo build --release --workspace
.\packaging\win11\Install-Win11Menu.ps1 -AppDir C:\Tools\QuickPhotoResizer
```

`-AppDir` must contain both `quick-photo-resizer.exe` and `qpr_shellext.dll`.
The script creates and trusts a self-signed certificate on your PC; pass
`-Thumbprint` and `-Publisher` to sign with your own certificate instead.
`Uninstall-Win11Menu.ps1` removes it again. The classic menu keeps working
either way.

## Building

Requires [Rust](https://rustup.rs) 1.98 or newer and [NASM](https://nasm.us)
on the `PATH` (the AVIF decoder assembles its fast paths with it;
`winget install NASM.NASM` on Windows).

```
cargo build --release          # target\release\quick-photo-resizer.exe
cargo test
```

Cross-compiling from Linux works with mingw-w64 installed:

```
rustup target add x86_64-pc-windows-gnu
cargo build --release --target x86_64-pc-windows-gnu
```

The app also builds and runs on Linux, which is handy for development; the
right-click menu is Windows only.

### Layout

| Path | What |
| --- | --- |
| `src/core/` | Presets and settings, the resize pipeline, output naming. No UI. |
| `src/ui/` | The window (egui): main view, crop editor, sheets, custom widgets. |
| `src/shell.rs` | Explorer menu registration. |
| `src/cli.rs` | Command line and the windowless preset mode. |
| `src/instance.rs` | Single-window hand-off when Explorer starts several copies. |
| `shellext/`, `packaging/win11/` | Optional Windows 11 menu. |
| `tools/make_icon.py` | Regenerates the icon files. |
| `about.toml`, `about.hbs` | Settings and layout for the licence notices. |

## License

[AGPL-3.0](LICENSE). The app is under this licence because the built-in HEIC
decoder ([`heic`](https://crates.io/crates/heic)) is.

### Licence notices of the components

The app is built from open-source components, many of which (MIT, BSD, ISC
and others) require their copyright notice to travel with every copy.
[`THIRD-PARTY-NOTICES.txt`](THIRD-PARTY-NOTICES.txt) holds all of them. It is
compiled into the `.exe`, so it is present even when only the `.exe` is
downloaded or updated: **⋯ → Help → Open-source licences** opens it. The
release `.zip` carries the file as well.

The build workflow regenerates it for every build with
[`cargo about`](https://github.com/EmbarkStudios/cargo-about). After adding
or updating a dependency, refresh the copy in the repository too:

```
cargo install cargo-about --locked --features cli
cargo about generate about.hbs -o THIRD-PARTY-NOTICES.txt
```

A dependency under a licence not listed in `about.toml` makes this fail
until the licence has been reviewed and added there.

HEIC uses the HEVC video codec, which may be covered by patents in some
countries regardless of the software licence. That is not a concern for
personal use; check before redistributing the app commercially.

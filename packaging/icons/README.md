# Conslab's icon and logo

The official logo, in three versions:

| File | What it is |
|---|---|
| `conslab-icon.svg` | The application icon: the logo on a dark rounded square. |
| `conslab-logo.svg` | The logo on its dark square (square corners). |
| `conslab-logo-transparent.svg` | The logo alone, on a transparent background. The interface draws it (toolbar, welcome screen, Explorer): `crates/ui-egui/src/icons/logo.rs` has its paths. |
| `conslab.png` | `conslab-icon.svg` at 256 × 256 pixels, corners transparent. The AppImage (`.github/workflows/package.yml`) and the main window (`window_icon` in `crates/ui-egui/src/lib.rs`) use it. |
| `conslab.ico` | `conslab.png` at sizes from 16 to 256 pixels. The Windows installer and its shortcuts use it (`packaging/windows/conslab.iss`). |

`conslab.png` is the icon's SVG rendered at 256 px (for example by a browser,
on a transparent background): render it again if the icon changes. If the logo
itself changes, update the paths in `icons/logo.rs` as well.

# Launcher assets

`launcher-landscape.png` is project artwork for the launcher. It contains no
extracted game artwork, logos or characters and depicts no game map. It
uses the `MIT OR Apache-2.0` license declared in the
[workspace manifest](../../../Cargo.toml).

The launcher animates the landscape at runtime with the project shader
`../src/launch_gui/launcher_sky.wesl`: warm light and embers for Reign of Chaos,
cold light, snow and an aurora for The Frozen Throne. These moods are launcher
decoration, not claims about the original game's appearance.

`launcher-logo.png` is derived from
[the project logo](../../../docs/branding/peacecraft3-logo.png) by
`tools/derive-brand-assets.py`.

`DejaVuSans.ttf` serves as the launcher font and a test fixture. See the
[font license and notices](FONT-LICENSE.txt). Imported game menus use the
fonts their source files define.

# Launcher assets

`launcher-landscape.png` is project artwork for the launcher. It contains no
extracted game artwork, logos or characters and depicts no game map. It
uses the `MIT OR Apache-2.0` license declared in the
[workspace manifest](../../../Cargo.toml).

The launcher animates the landscape at runtime with the project shader
`../src/launch_gui/launcher_sky.wesl`: warm light and embers for Reign of Chaos,
cold light, snow and an aurora for The Frozen Throne. The shader also draws the
keep on the right-hand hill, and the picture shifts with the pointer. These
moods are launcher decoration, not claims about the original game's appearance.

`launcher-logo.png` is derived from
[the project logo](../../../docs/branding/peacecraft3-logo.png) by
`tools/derive-brand-assets.py`.

`../src/launch_gui/launcher_forge.wesl` draws the shield, its controls, the
chains, and the snow and ice of The Frozen Throne procedurally; they have no
image files.

`GrenzeGotisch.ttf` sets launcher titles and control names, and `Grenze.ttf` its
running text. Both are unmodified variable fonts from
[Google Fonts](https://github.com/google/fonts) under the SIL Open Font License
1.1.

`DejaVuSans.ttf` sets launcher paths and log lines and is a test fixture. See the
[licenses and notices for all three](FONT-LICENSE.txt); release packages ship that file. Imported game menus use the
fonts their source files define.

# Fonts

The editor draws its text with two faces of **GNU FreeFont**, release 20120503, unmodified:

| File | SHA-256 |
|---|---|
| `FreeSans.ttf` | `c80858440d8fb618e0ac5ff6f16251dbfa6b3316f00f3cdd17d477297dd87b04` |
| `FreeMono.ttf` | `0517b67f1e50bbcde4e54834a5fa597be2526cf3cbb69487a9fbdb0de1a83b4c` |

Source: <https://ftp.gnu.org/gnu/freefont/freefont-ttf-20120503.zip> (signature
`freefont-ttf-20120503.zip.sig`, checked against the GNU keyring; signed by Steve White). The font
sources (FontForge `.sfd`) are in `freefont-src-20120503.tar.gz` in the same folder.

Licence: GPL-3.0-or-later, with the font exception: a document that embeds the font is not by itself
covered by the GPL. It matches the plugin's own licence. Copyright: the FreeFont authors (see the
release's `AUTHORS` and `CREDITS`).

egui's bundled fonts (`default_fonts`: Ubuntu-Light under the Ubuntu Font Licence, Noto Emoji
under the OFL) are turned off: neither licence is compatible with the GPL.

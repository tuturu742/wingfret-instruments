# Wingfret palette

One palette for the plugin window, the logo and anything else Wingfret draws. The neutrals and
the second highlight come from the Spinus DAW dark theme, so the plugin sits well in it; the
accent is Wingfret's own amber, used for the logo, the name and whatever is active.

The plugin's colours are in `crates/wingfret-plugin/src/palette.rs`; a test checks they match
this table. The logo uses `ACCENT` (dark backgrounds), `ACCENT_INK` (light backgrounds) and `BG`
(the icon's tile): see `design/tools/make_logo.py`.

## Interface

| Name | Colour | Use | From |
|---|---|---|---|
| `BG` | `#1e2227` | window background, icon tile | Spinus `background` |
| `PANEL` | `#2a2f36` | panels, the fretboard view's frame | Spinus `panel` |
| `RAISED` | `#343a42` | buttons, sliders, combo boxes | Spinus `panelHeader` |
| `HOVER` | `#3e454e` | a control under the pointer | between `RAISED` and `BODY_EDGE` |
| `BORDER` | `#14171b` | separators, outlines, slider tracks | Spinus `border` |
| `TEXT` | `#e6e9ec` | text | Spinus `text` |
| `DIM` | `#9aa3ad` | secondary text, fret numbers | Spinus `textDim` |
| `ACCENT` | `#e8a33c` | logo, name, active state, played notes | Wingfret amber |
| `ACCENT_INK` | `#a8620c` | the accent on light backgrounds (logo ink) | Wingfret amber, darkened |
| `ACCENT_ALT` | `#5c8dd6` | second highlight, links | Spinus `accentAlt` |
| `DANGER` | `#e05252` | errors | Spinus `danger` |

## Instrument drawing

| Name | Colour | Use | From |
|---|---|---|---|
| `BODY` | `#3a414b` | instrument bodies and headstocks | slate between `RAISED` and `HOVER` |
| `BODY_EDGE` | `#56606c` | body outline | slate |
| `BOARD` | `#3a2f2b` | fretboard (rosewood) | wood |
| `FRET` | `#b8bdc6` | frets | nickel |
| `NUT` | `#e6e1d3` | nut | bone |
| `INLAY` | `#8e959f` | inlays, fretless lines | pearl, grey |
| `STRING` | `#d5d8de` | plain strings | steel |
| `WOUND` | `#c9b38a` | wound strings | bronze |
| `PICKUP` | `#14171b` | pickups | `BORDER` |

Rules: one accent per screen area (amber); blue only where two highlights must be told apart;
the amber never on large areas (at most a 10-15% tint behind a highlighted region).

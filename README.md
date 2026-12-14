# mint-rabbit

A 3D model and vector texture painter. Its first export target is Animal
Crossing (GameCube) villagers in an [ac-decomp](https://github.com/ACreTeam/ac-decomp)
checkout. See [GLOSSARY.md](GLOSSARY.md) for the domain language and
[docs/adr](docs/adr) for design decisions.

## Usage

```sh
mint-rabbit [--decomp PATH/TO/ac-decomp] [--game-version GAFE01_00] [--project DIR]
```

The decomp's villager assets must first be extracted from your own disc image
in its `orig/` directory (`python configure.py && ninja pre-compile`, which
`just run --decomp PATH` does for you). `--decomp` defaults to the
`MINT_AC_DECOMP` environment variable.

File > Import villager… picks a villager by its thumbnail, in-game name,
species, or texture set, and shows it in the Model View (left) and Texture View
(right). Names are read from the disc image in the decomp's `orig/<version>/`
directory; without one, villagers show their texture set names. File > Open
decomp… opens another checkout.

The thumbnails above the Texture View choose the texture it shows and, for a
texture with several, the variant. Paint in it with the tools at its left:
Select (V), Pen (P), Brush (B), Ellipse (E), and Rectangle (R) for shapes,
Pencil (N), Eraser (Shift+E), and Fill (G) for pixels, and Stamp (S).
Painting goes on the picked layer, which must be visible and unlocked, in the
picked palette color and the style set in the bar above the view. A vector
layer holds shapes; a raster layer holds pixels, and Pen, Ellipse, and
Rectangle paint their finished shape into it. Tools that don't fit the picked
layer are disabled. With the Select tool and shapes picked, that bar shows and
changes their style instead, and can recolor, duplicate, reorder, and move them
to another layer.

The panel at the right holds the palette and the layers of the variant shown.
An imported image arrives as a locked raster layer named Base. Pixels no
visible layer covers show and export as the first palette entry. Double-click a
layer's name to rename it, or right-click it to rename, duplicate, copy to
other variants, rasterize, or delete it.

Stamps are saved groups of shapes, kept in the Stamp Library: one RON file per
stamp in `$XDG_DATA_HOME/mint-rabbit/stamps`, else
`~/.local/share/mint-rabbit/stamps` (File > Open stamp folder), shared by every
project and easy to copy or version. With shapes picked, Edit > Save as stamp…
or the stamp button in the style bar saves them with their colors under a
name. The Stamps section at the bottom of the dock lists them; it reads
the folder again when opened, and right-clicking a stamp renames or deletes it.
Clicking a stamp picks the Stamp tool (S), first asking which palette entry,
or new entry, each stamp color becomes, unless each matches an entry exactly.
Each click in either view then places a copy centered under the pointer, at
the texel size it was saved at, as one undo step: on a vector layer as shapes,
picked so the style bar can edit them, and on a raster layer as pixels.

Under the layers, Modifiers lists the picked layer's modifiers, which change
what it shows and exports without changing what it holds. Mirror reflects the
layer across a vertical line (X), a horizontal line (Y), or both; Radial turns
copies of it about a point, one at 180° or three at 90°. Copies draw beneath the
layer's own shapes and pixels and are cut off at the texture's edges. Drag the
arrow handles of a guide's lines in the Texture View, or type their positions;
they snap to half texels, and a 90° center to a pixel corner or center. Pixel
tools on a raster layer edit what it shows, copies included: the layer keeps
only what was drawn, recolors its own pixels at matching places, and erasing
clears every matching pixel, so erasing a copy erases what it copies. Apply
writes the first modifier's copies into the layer and removes it; a locked
layer's modifiers can only be turned on and off.

- Select: drag a shape to move it, the square handles outside its corners to
  scale (Shift keeps proportions), and the round handle to rotate (Shift snaps
  to 15°). With one shape picked, drag its anchors and handles to reshape it
  (Shift breaks a smooth anchor's handles apart), double-click its outline to
  add an anchor, and press Delete to remove the picked anchor or shapes.
- Pen: each click adds an anchor (drag to pull out handles), clicking the first
  anchor closes the path, Enter finishes it open, and Delete removes the last
  anchor.
- Pencil and Eraser: click or drag to set or clear pixels with a round tip as
  wide as the bar's width, rounded to whole pixels. Fill: click to fill the
  pixels joined to the one clicked that match it (a color, or empty), on the
  picked layer only.
- Escape drops a drawing in progress, puts shapes back during a transform, and
  otherwise clears the picks. Backspace works like Delete. Scroll to zoom,
  middle-drag to pan, and middle double-click to fit.
- Ctrl+Z undoes, Ctrl+Shift+Z or Ctrl+Y redoes, Ctrl+S saves, and Ctrl+D
  duplicates the picked shapes.

The Model View has two modes, chosen in the strip above it. In Orbit, drag to
turn the camera. In Paint, the tools draw on the model where the pointer meets
it, into the texture there, which a press shows in the Texture View;
middle-drag turns the camera. A brush, pencil, or eraser stroke that leaves a
UV island (where the UVs are cut or folded) or crosses a repeat of the texture
breaks there into a piece on each side, and a stroke's part on another texture
is dropped. Pen anchors and box corners stay on one texture. Select there only
picks the shape under a click, and Enter, Escape, and Delete work as over the
Texture View. In either mode, scroll to zoom. The view under the pointer shows
what the tool paints around it, and the Ghost Cursor shows the same at the
pointer's matching point in the other view, on every part of the model that
shows that texture point (for a stamp, the box around it and a small ring at
its center); View > Ghost Cursor in the other view turns it off.

The animation picker beside the modes plays one of the decomp's villager
animations on the model in Orbit (picking one in Paint switches to Orbit) at
the game's speed, with play/pause and a slider over its poses, a game tick
(half a frame) apart. Every animation loops: those the game loops wrap as it
does, and the rest start over after their last frame. Pose shows the project's
pose again, and so does Paint, so painting meets a model that holds still. The
preview moves the model only: the eyes and mouth keep the variants shown, and
the game's extra layers (talking, held items, looking at the player) don't
play.

A project saves as a folder (File > Save, Save as).

mint-rabbit has no geometry tools; edit the model in Blender instead. File >
Send to model file… writes it as glTF binary (`.glb`), with a PNG of each
texture's shown variant beside it, and the project remembers that file and
takes the model as the file holds it. In Blender, File > Import > glTF 2.0
with **Merge Vertices** on, or the model arrives split at its UV seams, and
**Pack Images** off, or Image > Reload won't see new paint. The model is posed
as in the Model View and about 3 m tall. Weight each vertex fully to one bone,
keep to the existing materials, and leave at least one face on each texture;
the bones can't change. Export it over the same file as glTF Binary (File >
Export > glTF 2.0), and mint-rabbit reads it again as one undo step, also when
the project opens after the file changed; Reload model file does so by hand,
and a file it can't read leaves the project as it was and says why. Saving the
project rewrites the PNGs. Copy model file path and Open model file folder help
find the file from Blender.

The File menu's exports replace the imported villager's texture set or its
model in the decomp, after which the decomp must be built with
`python configure.py --non-matching && ninja`. Replacing the model changes every
villager drawn on it. The status bar says whether the project can export, and
if not, why.

File > Make a new villager… turns the project into a villager the game doesn't
have, with its own name, catchphrase, personality, and villager slot (0 to 16,
which fixes its ID in saves). It keeps the imported villager's clothes,
umbrella, house, and voice. File > Export mod then writes it to the decomp's
`mods/<name>/`, drawn on its own copy of the model if its geometry was edited,
and on the imported villager's model if not. Exporting a mod needs a decomp
with a mod loader (`tools/mods.py`), such as
[this fork's](https://github.com/krscott/ac-decomp) (see its `mods/README.md`);
a modded build (`python configure.py --non-matching && ninja`, not PAL) then
includes every mod there.

To try the app without a disc, `just demo` writes a generated villager to a
decomp-shaped directory and opens it.

## Development

Enter the development shell with `nix develop`, then run:

```sh
just build
just run --decomp PATH
just test
just format
just check
```

The decomp recipes take an ac-decomp checkout as PATH, which defaults to
`MINT_AC_DECOMP`.

- `just test-decomp-sources [PATH]` parses every model source and the
  villager table of a decomp checkout, built or not.
- `just test-decomp [PATH]` also round-trips every villager (import, export,
  import, also through a model file), saves and loads each as a project,
  checks that each texture and model export could replace its source in the
  decomp, and reads the villager names from the disc image when there is an
  uncompressed one; it needs a built checkout.
- `just ingame-decomp [PATH]` and `just ingame [STARTER...]` build a scratch
  copy of a decomp with your exports and play it in Dolphin; see
  [docs/in-game-testing.md](docs/in-game-testing.md).
- `just snapshot [PATH]` renders the first villager of a decomp (the demo
  when neither is given) offscreen to `target/model-view.png`; it needs a
  GPU.

`just check` checks formatting, runs ShellCheck and Clippy, and validates the
flake without rewriting source files. Formatting and shell checks cover tracked
files; stage new files with `git add` to include them.

Install the formatting hook with `just install-hooks`. It formats fully staged
files and leaves partially staged files alone.

Update dependencies with `nix flake update`.

## License

mint-rabbit is licensed under the GNU General Public License, version 3 only
(`GPL-3.0-only`); see [LICENSE](LICENSE).

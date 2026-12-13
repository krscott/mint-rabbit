# In-game testing

How to see an export in the game: build a scratch copy of the decomp with
the export in it, and play it in Dolphin in a new town whose first villagers
are the ones being checked.

## Needs

- An ac-decomp checkout with the mod loader and `--starters`, such as
  [this fork](https://github.com/krscott/ac-decomp), with your US disc image
  in `orig/GAFE01_00`. PAL builds leave mods out.
- Nix on x86_64 Linux, which the decomp's dev shell needs. The recipes take
  Dolphin from this flake's nixpkgs.
- An X11 display, or XWayland, for Dolphin.

## Steps

1. `just ingame-decomp [DECOMP]` clones DECOMP (default `$MINT_AC_DECOMP`)
   to `target/ingame/decomp`, replacing any earlier copy, links its disc
   image in, and extracts its assets. The copy is of the checkout's HEAD;
   uncommitted changes are left out.
2. Open that copy in mint-rabbit (`--decomp target/ingame/decomp`) and
   export there: Export mod, Replace texture set, or Replace model.
3. `just ingame [STARTER...]` builds the copy as non-matching, puts the build
   on a copy of the disc in `target/ingame/disc`, and starts Dolphin. Each
   STARTER is a villager that a new town starts with (at most 6): a mod's
   name, or a villager's index, which is its ID − 0xE000 and the number in
   its `NPC_<NAME>` define in the decomp's `include/m_name_table.h`.
4. Start a new game. Starters only apply when the game makes a new town, so
   delete `target/ingame/user/GC` first to start over with a blank memory
   card.

Dolphin keeps its settings, memory card, and save states in
`target/ingame/user`. Each start overwrites its `Dolphin.ini` and
`GCPadNew.ini` from [`scripts/ingame`](../scripts/ingame). Close Dolphin
before building or copying again; the recipes refuse while it runs.

## Controls

The GameCube controller is on the keyboard:

| Controller | Key |
| --- | --- |
| A, B, X, Y, Z | X, Z, C, S, D |
| Start | Return |
| L, R | Q, W |
| Main stick | Arrow keys (Shift for half tilt) |
| C-stick (up, left, down, right) | I, J, K, L |
| D-pad (up, left, down, right) | T, F, G, H |

Dolphin's save states: Shift+F1 to F8 save a slot, F1 to F8 load it. A state
belongs to one build; after a rebuild, start again from the memory card.

## The game

- The opening asks for the time, your name, and the town's name. Check the
  text before confirming, since a long press types a character twice.
- Talk to a villager with A, facing them; B ends the talk without starting
  another. Their eyes and mouth change as they talk and react.
- To save to the memory card, talk to the gyroid in front of your house,
  choose Save, and go into the house. A villager asks whether to save and
  quit or save and continue, close up. On the first day the gyroid only
  offers to save once you've talked to a villager.

## Reading memory

A save state holds the game's memory, which shows what the screen can't,
such as which villagers live in the town. In Dolphin 2606, its LZ4 block
(Python's `lz4.block`) follows a header: the length `n` of Dolphin's version
string is a little-endian u32 at 0x1c, the string starts at 0x20, the
uncompressed size is a u64 at `0x28 + n`, the block's length an i32 at
`0x30 + n`, and the block starts at `0x34 + n`. Memory from 0x80000000
starts in the decompressed data where the disc header is: `GAFE01`,
followed at 0x1c by `c2339f3d`.

- A town's villagers are 15 records of 0x988 bytes, each starting with the
  villager's big-endian ID, with its catchphrase at 0x89d. Search for a
  catchphrase to find them. Bytes 0x899 to 0x89c place its house: the map's
  column and row (A is 1), then the unit within that acre, 0 to 15 across
  and down.
- A villager's 8 eye and 6 mouth textures are listed as big-endian pointers
  in its draw row. Find an exported texture's bytes, then the list of their
  addresses.

## Headless

Agents can play it on a private display with
[framewisp](https://github.com/krscott/framewisp):

```sh
scripts/ingame.sh build [STARTER...]
framewisp game run --x11 --width 1280 --height 1056 -- scripts/ingame.sh play
framewisp game key --hold 0.15 x            # press A
framewisp game key --hold 1 z+Right         # run right
framewisp game screenshot shot.png
```

Build outside `run`: it gives the app a disposable `HOME`, where Nix has
none of your caches or settings. Dolphin then draws with framewisp's
software Vulkan, which is fast enough to play. `run` stays in the
foreground for the whole session, so give it a long timeout.

framewisp's `Shift+F1` also reaches Dolphin as a plain F1, which loads slot
1 before saving over it. Delete the slot's file in
`target/ingame/user/StateSaves` before saving to it.
<!-- TODO: remove this workaround once krscott/framewisp#243 is fixed. -->

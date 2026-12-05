# New villagers export as decomp mods

A project that makes a new Animal Crossing villager exports it as a mod: a
self-contained folder, `mods/<name>/` in the decomp checkout, that a generic
mod loader in the decomp builds into `foresta.rel` in non-matching builds
only. The folder holds generated C for the textures and any model, and a
`villager.json` giving the villager's row in each of the game's tables by
field name, which the loader checks and writes into the tables as C.
mint-rabbit never edits decomp sources to add a villager. The loader, not each
mod, owns every change the game needs to accept more villagers, so adding one
is an export and a rebuild with nothing pasted by hand.

Each mod adds one villager with a new ID rather than taking over an existing
one. Its name and catchphrase come from compiled tables instead of the disc,
its dialogue comes from its personality, and its house reuses an existing
interior. The project picks a slot that fixes the villager's ID, because save
files store villagers by ID. Everything else (clothes, house, voice, how it
joins a town) is read from the base villager's rows at export, rather than
copied into the project, until the app edits them. A mod carries its own model
only when its geometry differs from the base model's, and names every global
symbol it defines after `mod_<name>`, which no symbol of the game's has, so
mods never clash with the game, share, or depend on one another.

The loader writes the mod villagers' rows into a generated include, which the
game's tables include unconditionally, after the original villagers and
before the two test villagers. Without mods the include is empty, so the
tables need no preprocessor conditionals. mint-rabbit's C reader skips that
include, so it keeps reading the original game's tables from a modded
checkout.

## Considered Options

- **Print table entries to paste**: no decomp changes, but every villager
  means editing `npc_draw_data.c`, `configure.py`, and four parallel tables by
  hand.
- **mint-rabbit edits decomp sources**: no manual step, but it rewrites
  thousands of lines it doesn't own and conflicts with upstream merges.
- **Take over existing villager IDs**: no count changes, but every new
  villager costs an original one, and keeps its name.
- **Table rows as C in the mod**: the loader just pastes them in, but every
  mod must lay out one preprocessor section per table in step with the
  loader, and its mistakes surface as compile errors in generated code
  rather than as the loader naming the field at fault.
- **Species mods shared by villager mods**: one copy of a new species' model,
  but mint-rabbit would have to import mods, and mods would depend on each
  other.

## Consequences

- The game stores a villager's name ID in a byte with `0xFF` meaning none,
  and tracks which villagers have appeared in 256 bits, so there are at most
  17 new villagers (indices 236 to 252, which moves the test villagers to as
  high as 253 and 254) until the save format changes.
- New villagers can't be islanders, whose tables and GBA textures are fixed.
- A save made with mods refers to villager IDs the original game lacks.
- Two villagers of one new species each carry a copy of its model.
- The decomp's table sources may use no preprocessor conditionals, or
  mint-rabbit can't read them.

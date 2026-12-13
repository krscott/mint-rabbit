//! Reads villagers from a built decomp checkout as projects, and writes
//! exported texture sets and models back into it.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use glam::{UVec2, Vec2, Vec3};
use mint_core::{
    Animation, Corner, ExportTarget, IndexedImage, Material, MaterialId, Mesh, Model, NodeId,
    Palette, Project, Rgba8, RgbaImage, Slot, Texture, TextureId, Transform, Triangle, Variant,
    Vertex,
};

use crate::anim;
use crate::c::{CError, CFile, Expr, Init};
use crate::disc::{self, NamesError};
use crate::gbi::{self, DrawState, RawVtx, TexSource};
use crate::gx;
use crate::{Export, TextureExport};
use crate::{
    OPTION_MODEL, OPTION_TEXTURE_SET, SLOT_BODY, SLOT_CLOTHING, SLOT_EYES, SLOT_MOUTH, TARGET,
};

/// The animation whose first frame poses imported models.
const POSE_ANIMATION: &str = "cKF_ba_r_npc_1_wait1";
pub(crate) const POSE_FILE: &str = "src/data/npc/npc_1_wait1.c";
/// Where the villager animations are, one per file: `npc_1_<name>.c`
/// defines one named `cKF_ba_r_*`, mostly `cKF_ba_r_npc_1_<name>`.
const ANIMATION_DIR: &str = "src/data/npc";
const ANIMATION_PREFIX: &str = "npc_1_";
const ANIMATION_SYMBOL_PREFIX: &str = "cKF_ba_r_";
pub(crate) const DRAW_DATA_FILE: &str = "src/data/npc/npc_draw_data.c";
pub(crate) const DRAW_DATA_TABLE: &str = "npc_draw_data_tbl";
/// How each villager joins a town, in villager table order.
pub(crate) const GROW_FILE: &str = "src/data/npc/grow_list.c";
pub(crate) const GROW_LIST: &str = "npc_grow_list";
pub(crate) const GROW_ISLANDER: &str = "mNpc_GROW_ISLANDER";
/// The placeholder model of unused villager table entries.
const UNUSED_MODEL: &str = "end_1";
/// Species by model prefix (`cat` of `cat_1`).
const SPECIES: [(&str, &str); 32] = [
    ("ant", "Anteater"),
    ("bea", "Bear"),
    ("brd", "Bird"),
    ("bul", "Bull"),
    ("cat", "Cat"),
    ("cbr", "Cub"),
    ("chn", "Chicken"),
    ("cow", "Cow"),
    ("crd", "Alligator"),
    ("dog", "Dog"),
    ("duk", "Duck"),
    ("elp", "Elephant"),
    ("flg", "Frog"),
    ("goa", "Goat"),
    ("gor", "Gorilla"),
    ("hip", "Hippo"),
    ("hrs", "Horse"),
    ("kal", "Koala"),
    ("kgr", "Kangaroo"),
    ("lon", "Lion"),
    ("mus", "Mouse"),
    ("oct", "Octopus"),
    ("ost", "Ostrich"),
    ("pbr", "Eagle"),
    ("pgn", "Penguin"),
    ("pig", "Pig"),
    ("rbt", "Rabbit"),
    ("rhn", "Rhino"),
    ("shp", "Sheep"),
    ("squ", "Squirrel"),
    ("tig", "Tiger"),
    ("wol", "Wolf"),
];

/// Villagers come first in the villager table; special characters, test
/// entries, and unused entries follow.
pub const VILLAGER_COUNT: usize = 236;
const CLOTHING_PREVIEW: Rgba8 = Rgba8::new(200, 200, 210, 255);

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("{0} is not an ac-decomp checkout: {1} is missing")]
    NotDecomp(PathBuf, PathBuf),
    #[error(
        "{0} is missing, so the decomp has no extracted assets for {1}: check the version, or build the decomp once (`python configure.py && ninja`) with your disc image in orig/{1}"
    )]
    NotBuilt(PathBuf, String),
    #[error(transparent)]
    C(#[from] CError),
    #[error("{0}: {1}")]
    Io(PathBuf, std::io::Error),
    #[error("{file}: {problem}")]
    Malformed { file: PathBuf, problem: String },
    #[error("{model}, joint {joint} ({dl}): {source}")]
    DisplayList {
        model: String,
        joint: usize,
        dl: String,
        source: gbi::DlError,
    },
    #[error("{model}: {problem}")]
    Model { model: String, problem: String },
    #[error(transparent)]
    Anim(#[from] anim::AnimError),
    #[error(transparent)]
    Project(#[from] mint_core::ProjectError),
    #[error(transparent)]
    Texture(#[from] mint_core::TextureError),
    #[error("{name}: {source}")]
    Gx { name: String, source: gx::GxError },
}

#[derive(Debug, thiserror::Error)]
pub enum WriteError {
    #[error("texture set {0} is not in the villager table")]
    NotInTable(String),
    #[error("no villager in the villager table is drawn on model {0}")]
    ModelNotInTable(String),
    #[error("the exported model {model} wouldn't import with texture set {texture_set}: {source}")]
    Redraw {
        model: String,
        texture_set: String,
        source: Box<ImportError>,
    },
    #[error(
        "the exported model {model} would load textures {actual:?}, but it loads {expected:?} now, which every texture set drawn on it is made for"
    )]
    ModelLoads {
        model: String,
        expected: Vec<(Slot, UVec2)>,
        actual: Vec<(Slot, UVec2)>,
    },
    #[error(transparent)]
    Export(#[from] crate::ExportError),
    #[error(transparent)]
    Villager(#[from] crate::VillagerError),
    #[error("the project changes a villager the game has; only a new villager exports as a mod")]
    NotNewVillager,
    #[error("texture set {0} is not a villager's, so a new villager can't be based on it")]
    BaseNotVillager(String),
    #[error(
        "villager slot {slot} is taken by mod {by}; choose another slot, or delete mods/{by} if it is an earlier export of this villager"
    )]
    SlotTaken { slot: u8, by: String },
    #[error("{0} has no mod loader (tools/mods.py) to build mods; use a decomp that has one")]
    NoModLoader(PathBuf),
    #[error(
        "{0} is a link, which exporting would replace with a folder; remove the link, or choose another mod name"
    )]
    ModIsLink(PathBuf),
    #[error("{0} isn't a villager file the decomp's mod loader reads ({1}); fix or remove it")]
    BadModFile(PathBuf, String),
    #[error("{0} builds don't include mods; use another game version, such as GAFE01_00")]
    NoModsForVersion(String),
    #[error(
        "{0} wasn't written by mint-rabbit, so exporting won't replace it; choose another mod name"
    )]
    NotOurMod(PathBuf),
    #[error(
        "texture set {texture_set} is drawn on model {actual}, but the project's model is {expected}"
    )]
    OtherModel {
        texture_set: String,
        actual: String,
        expected: String,
    },
    #[error(
        "the textures differ in slot or size from those model {model} reads for {texture_set}: it reads {expected:?}, the export has {actual:?}"
    )]
    TextureSizes {
        model: String,
        texture_set: String,
        expected: Vec<(Slot, UVec2)>,
        actual: Vec<(Slot, UVec2)>,
    },
    #[error(
        "the villager table lists {texture_set}'s arrays as {table:?}, but the export names them {export:?}"
    )]
    TableNames {
        texture_set: String,
        table: Vec<String>,
        export: Vec<String>,
    },
    #[error(
        "{path} defines different arrays than the export would; missing from the export: {missing:?}; only in the export: {extra:?}"
    )]
    Symbols {
        path: PathBuf,
        missing: Vec<String>,
        extra: Vec<String>,
    },
    #[error(transparent)]
    Read(#[from] ImportError),
    #[error("{0}: {1}")]
    Io(PathBuf, std::io::Error),
}

/// A built ac-decomp checkout.
#[derive(Clone, Debug)]
pub struct Decomp {
    root: PathBuf,
    version: String,
}

/// One entry of the villager table: a texture set drawn on a model. Most
/// entries are villagers; the rest are special characters, test entries,
/// and unused entries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VillagerRef {
    /// Position in `npc_draw_data_tbl`.
    pub index: usize,
    /// Model name, such as `cat_1`.
    pub model: String,
    /// Texture set name, such as `cat_2`.
    pub texture_set: String,
    pub(crate) tmem: String,
    pub(crate) palette: String,
    pub(crate) eyes: Vec<String>,
    pub(crate) mouths: Vec<String>,
    pub(crate) fields: TableFields,
}

/// The parts of a villager table entry besides its model and textures, as C.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct TableFields {
    pub model_bank: String,
    pub texture_bank: String,
    /// Texture data fields after the mouth list.
    pub texture_extra: Vec<String>,
    /// Entry fields after the texture data: scale, talk type, and so on.
    pub extra: Vec<String>,
}

impl VillagerRef {
    /// Whether the entry is a villager, rather than a special character,
    /// test entry, or unused entry.
    #[must_use]
    pub fn is_villager(&self) -> bool {
        self.index < VILLAGER_COUNT
    }

    /// Whether the entry is unused, drawing only a placeholder model.
    #[must_use]
    pub fn is_unused(&self) -> bool {
        self.model == UNUSED_MODEL
    }

    /// The species of the entry's model, such as `Cat` for `cat_1`.
    #[must_use]
    pub fn species(&self) -> Option<&'static str> {
        let (prefix, _) = self.model.split_once('_')?;
        SPECIES.iter().find(|(p, _)| *p == prefix).map(|(_, s)| *s)
    }
}

impl Decomp {
    /// Opens a checkout built for `version`, such as `GAFE01_00`.
    pub fn open(root: impl Into<PathBuf>, version: impl Into<String>) -> Result<Self, ImportError> {
        let d = Self {
            root: root.into(),
            version: version.into(),
        };
        let marker = d.root.join(DRAW_DATA_FILE);
        if !marker.is_file() {
            return Err(ImportError::NotDecomp(d.root.clone(), marker));
        }
        let assets = d.build_include().join("assets/npc");
        if !assets.is_dir() {
            return Err(ImportError::NotBuilt(assets, d.version.clone()));
        }
        Ok(d)
    }

    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The game version the checkout is built for, such as `GAFE01_00`.
    #[must_use]
    pub fn version(&self) -> &str {
        &self.version
    }

    fn build_include(&self) -> PathBuf {
        self.root.join("build").join(&self.version).join("include")
    }

    fn include_dirs(&self) -> Vec<PathBuf> {
        vec![self.build_include(), self.root.join("include")]
    }

    pub(crate) fn read(&self, rel: impl AsRef<Path>) -> Result<CFile, ImportError> {
        Ok(CFile::read(&self.root.join(rel), &self.include_dirs())?)
    }

    /// Lists the villager table, in table order.
    pub fn villagers(&self) -> Result<Vec<VillagerRef>, ImportError> {
        let file = self.read(DRAW_DATA_FILE)?;
        parse_villagers(&file)
    }

    /// The names of the villager animations, such as `wait1`, sorted.
    pub fn animations(&self) -> Result<Vec<String>, ImportError> {
        let dir = self.root.join(ANIMATION_DIR);
        let entries = std::fs::read_dir(&dir).map_err(|e| ImportError::Io(dir.clone(), e))?;
        let mut names = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|e| ImportError::Io(dir.clone(), e))?;
            let file = entry.file_name();
            if let Some(name) = file
                .to_str()
                .and_then(|f| f.strip_prefix(ANIMATION_PREFIX))
                .and_then(|f| f.strip_suffix(".c"))
            {
                names.push(name.to_owned());
            }
        }
        names.sort();
        Ok(names)
    }

    /// Villager animation `name`, one of [`Self::animations`], for the
    /// villager skeleton, whose joints are nodes by index.
    pub fn animation(&self, name: &str) -> Result<Animation, ImportError> {
        let rel = format!("{ANIMATION_DIR}/{ANIMATION_PREFIX}{name}.c");
        let file = self.read(&rel)?;
        // The animation the file defines, which a few name differently
        // from the file.
        let symbol = file
            .decls
            .iter()
            .map(|d| d.name.as_str())
            .find(|n| n.starts_with(ANIMATION_SYMBOL_PREFIX))
            .ok_or_else(|| ImportError::Malformed {
                file: self.root.join(&rel),
                problem: format!("defines no {ANIMATION_SYMBOL_PREFIX}* animation"),
            })?
            .to_owned();
        let mut animation = anim::animation(&file, &symbol, crate::VILLAGER_JOINT_CHILDREN.len())?;
        name.clone_into(&mut animation.name);
        Ok(animation)
    }

    /// The in-game names of the villagers, in villager table order, read
    /// from the disc image in `orig/<version>`.
    pub fn villager_names(&self) -> Result<Vec<String>, NamesError> {
        disc::villager_names(&self.root.join("orig").join(&self.version))
    }

    /// Which villagers live on the island, by villager table index.
    pub fn islanders(&self) -> Result<Vec<bool>, ImportError> {
        let file = self.read(GROW_FILE)?;
        let list = file
            .get(GROW_LIST)
            .and_then(|d| ident_list(&d.init))
            .ok_or_else(|| malformed(&file, format!("{GROW_LIST} is not a list of names")))?;
        Ok(list.iter().map(|g| g == GROW_ISLANDER).collect())
    }

    /// The villager table entry for texture set `texture_set`.
    pub fn villager(&self, texture_set: &str) -> Result<VillagerRef, WriteError> {
        self.villagers()?
            .into_iter()
            .find(|v| v.texture_set == texture_set)
            .ok_or_else(|| WriteError::NotInTable(texture_set.to_owned()))
    }

    fn texture_path(texture_set: &str) -> String {
        format!("src/data/npc/model/tex/{texture_set}.c")
    }

    /// Checks that `export` can replace the source of an existing texture
    /// set: the set must be in the villager table on the export's model,
    /// listing the export's arrays in the same order; its textures must have
    /// the slots and sizes the model reads; and its file must define the same
    /// arrays, so the table still links. Returns the path of that file.
    pub fn check_texture_set(&self, export: &TextureExport) -> Result<PathBuf, WriteError> {
        let set = &export.texture_set;
        let v = self.villager(set)?;
        if v.model != export.model {
            return Err(WriteError::OtherModel {
                texture_set: set.clone(),
                actual: v.model,
                expected: export.model.clone(),
            });
        }
        let s = &export.symbols;
        let names = |v: &VillagerRef| {
            let mut out = vec![v.tmem.clone(), v.palette.clone()];
            out.extend(v.eyes.iter().chain(&v.mouths).cloned());
            out
        };
        let mut ours = vec![s.body.clone(), s.palette.clone()];
        ours.extend(s.eyes.iter().chain(&s.mouths).cloned());
        if names(&v) != ours {
            return Err(WriteError::TableNames {
                texture_set: set.clone(),
                table: names(&v),
                export: ours,
            });
        }
        self.check_sizes(export, &v)?;
        let rel = Self::texture_path(set);
        let existing: BTreeSet<String> =
            self.read(&rel)?.decls.into_iter().map(|d| d.name).collect();
        let exported: BTreeSet<String> = export.symbols.all().cloned().collect();
        let path = self.root.join(rel);
        if existing != exported {
            return Err(WriteError::Symbols {
                path,
                missing: existing.difference(&exported).cloned().collect(),
                extra: exported.difference(&existing).cloned().collect(),
            });
        }
        Ok(path)
    }

    /// Checks that `export`'s textures have the slots and sizes the model of
    /// villager `v` reads.
    fn check_sizes(&self, export: &TextureExport, v: &VillagerRef) -> Result<(), WriteError> {
        let expected = crate::export::texture_sizes(&self.import(v)?);
        if expected == export.texture_sizes {
            Ok(())
        } else {
            Err(WriteError::TextureSizes {
                model: v.model.clone(),
                texture_set: v.texture_set.clone(),
                expected,
                actual: export.texture_sizes.clone(),
            })
        }
    }

    /// Replaces the source of an existing texture set with `export`, after
    /// [`Self::check_texture_set`], so the next build draws that villager
    /// with the exported textures. Returns the path written.
    ///
    /// The game then no longer matches the original, so the decomp must be
    /// configured with `python configure.py --non-matching` to build it.
    pub fn write_texture_set(&self, export: &TextureExport) -> Result<PathBuf, WriteError> {
        let path = self.check_texture_set(export)?;
        mint_core::file::write_atomic(&path, export.texture_c.as_bytes())
            .map_err(|e| WriteError::Io(path.clone(), e))?;
        Ok(path)
    }

    fn model_path(model: &str) -> String {
        format!("src/data/npc/model/mdl/{model}.c")
    }

    /// Checks that `export`'s model can replace the source of the model of
    /// the same name: a villager in the table must be drawn on it; the
    /// exported model must load textures of the slots and sizes the model
    /// loads now, which every texture set drawn on it is made for, so that
    /// villager imports from it with its own texture set; and the export
    /// must define every array the file shares with other files (its
    /// skeleton), so whatever refers to them still links. Returns the path
    /// of that file.
    pub fn check_model(&self, export: &Export) -> Result<PathBuf, WriteError> {
        let model = export.model();
        let v = self
            .villagers()?
            .into_iter()
            .find(|v| v.model == model)
            .ok_or_else(|| WriteError::ModelNotInTable(model.to_owned()))?;
        let rel = Self::model_path(model);
        let path = self.root.join(&rel);
        let existing = self.read(&rel)?;
        let exported = CFile::parse_str(&path, &export.model_c).map_err(ImportError::from)?;
        let tex = self.read(Self::texture_path(&v.texture_set))?;
        let pose = self.read(POSE_FILE)?;
        let loads =
            build_project(&existing, &tex, &pose, &v).map(|p| crate::export::texture_sizes(&p))?;
        let redrawn =
            build_project(&exported, &tex, &pose, &v).map_err(|e| WriteError::Redraw {
                model: model.to_owned(),
                texture_set: v.texture_set.clone(),
                source: Box::new(e),
            })?;
        let redrawn_loads = crate::export::texture_sizes(&redrawn);
        if redrawn_loads != loads {
            return Err(WriteError::ModelLoads {
                model: model.to_owned(),
                expected: loads,
                actual: redrawn_loads,
            });
        }
        // A static array, such as a display list, is the file's own.
        let shared = |file: &CFile| -> BTreeSet<String> {
            file.decls
                .iter()
                .filter(|d| !d.is_static)
                .map(|d| d.name.clone())
                .collect()
        };
        let (existing, exported) = (shared(&existing), shared(&exported));
        let missing: Vec<String> = existing.difference(&exported).cloned().collect();
        if !missing.is_empty() {
            return Err(WriteError::Symbols {
                path,
                missing,
                extra: exported.difference(&existing).cloned().collect(),
            });
        }
        Ok(path)
    }

    /// Replaces the source of `export`'s model, after
    /// [`Self::check_model`], so the next build draws every villager on that
    /// model with the exported geometry. Returns the path written.
    ///
    /// As with [`Self::write_texture_set`], the decomp must then be
    /// configured with `python configure.py --non-matching` to build it.
    pub fn write_model(&self, export: &Export) -> Result<PathBuf, WriteError> {
        let path = self.check_model(export)?;
        mint_core::file::write_atomic(&path, export.model_c.as_bytes())
            .map_err(|e| WriteError::Io(path.clone(), e))?;
        Ok(path)
    }

    /// Imports one villager as a project.
    pub fn import(&self, v: &VillagerRef) -> Result<Project, ImportError> {
        let model_file = self.read(Self::model_path(&v.model))?;
        let tex_file = self.read(Self::texture_path(&v.texture_set))?;
        let pose_file = self.read(POSE_FILE)?;
        build_project(&model_file, &tex_file, &pose_file, v)
    }
}

pub(crate) fn malformed(file: &CFile, problem: impl Into<String>) -> ImportError {
    ImportError::Malformed {
        file: file.path.clone(),
        problem: problem.into(),
    }
}

pub(crate) fn ident_list(init: &Init) -> Option<Vec<String>> {
    init.as_list()?
        .iter()
        .map(|i| i.as_expr()?.as_ident().map(str::to_owned))
        .collect()
}

pub(crate) fn parse_villagers(file: &CFile) -> Result<Vec<VillagerRef>, ImportError> {
    let table = file
        .get(DRAW_DATA_TABLE)
        .and_then(|d| d.init.as_list())
        .ok_or_else(|| malformed(file, format!("{DRAW_DATA_TABLE} is missing")))?;
    let mut out = Vec::new();
    for (index, entry) in table.iter().enumerate() {
        let bad = |what: &str| malformed(file, format!("{DRAW_DATA_TABLE}[{index}]: {what}"));
        let fields = entry
            .as_list()
            .ok_or_else(|| bad("entry is not a brace list"))?;
        let Some(Expr::AddrOf(skel)) = fields.get(2).and_then(Init::as_expr) else {
            return Err(bad("third field is not &skeleton"));
        };
        let model = skel
            .as_ident()
            .and_then(|s| s.strip_prefix("cKF_bs_r_"))
            .ok_or_else(|| bad("skeleton name lacks cKF_bs_r_ prefix"))?
            .to_owned();
        let tex = fields
            .get(3)
            .and_then(Init::as_list)
            .ok_or_else(|| bad("texture data is not a brace list"))?;
        let name_at = |i: usize| tex.get(i).and_then(Init::as_expr).and_then(Expr::as_ident);
        let (Some(tmem), Some(palette)) = (name_at(0), name_at(1)) else {
            return Err(bad("texture or palette is not a name"));
        };
        let Some(texture_set) = tmem.strip_suffix("_tmem_txt") else {
            // Entries without a body texture (NULL) are not villagers.
            continue;
        };
        let names = |i: usize| {
            tex.get(i)
                .and_then(ident_list)
                .map(|v| v.into_iter().filter(|n| n != "NULL").collect::<Vec<_>>())
                .ok_or_else(|| bad("eye or mouth list is malformed"))
        };
        let c = |fields: &[Init]| fields.iter().map(ToString::to_string).collect();
        out.push(VillagerRef {
            index,
            model,
            texture_set: texture_set.to_owned(),
            tmem: tmem.to_owned(),
            palette: palette.to_owned(),
            eyes: names(2)?,
            mouths: names(3)?,
            fields: TableFields {
                model_bank: fields[0].to_string(),
                texture_bank: fields
                    .get(1)
                    .ok_or_else(|| bad("entry has no texture bank"))?
                    .to_string(),
                texture_extra: c(tex.get(4..).unwrap_or_default()),
                extra: c(fields.get(4..).unwrap_or_default()),
            },
        });
    }
    Ok(out)
}

struct Joint {
    dl: Option<String>,
    children: usize,
    translation: [i64; 3],
}

fn joints(file: &CFile, model: &str) -> Result<Vec<Joint>, ImportError> {
    let skel_name = format!("cKF_bs_r_{model}");
    let skel = file
        .get(&skel_name)
        .and_then(|d| d.init.as_list())
        .ok_or_else(|| malformed(file, format!("{skel_name} is missing")))?;
    let table_name = skel
        .get(2)
        .and_then(Init::as_expr)
        .and_then(Expr::as_ident)
        .ok_or_else(|| malformed(file, format!("{skel_name} has no joint table")))?;
    let table = file
        .get(table_name)
        .and_then(|d| d.init.as_list())
        .ok_or_else(|| malformed(file, format!("{table_name} is missing")))?;
    table
        .iter()
        .enumerate()
        .map(|(i, j)| {
            let bad = || malformed(file, format!("{table_name}[{i}] is malformed"));
            let f = j.as_list().ok_or_else(bad)?;
            if f.len() != 6 {
                return Err(bad());
            }
            let dl = f[0].as_expr().and_then(Expr::as_ident).ok_or_else(bad)?;
            // Translucent (XLU) joints draw after every opaque one, with their
            // own depth rules; villagers do not use them.
            if f[2].as_expr().and_then(Expr::as_ident) != Some("cKF_JOINT_FLAG_DISP_OPA") {
                return Err(malformed(
                    file,
                    format!("{table_name}[{i}] is not drawn opaque (cKF_JOINT_FLAG_DISP_OPA)"),
                ));
            }
            let int = |k: usize| f[k].as_expr().and_then(Expr::as_int).ok_or_else(bad);
            Ok(Joint {
                dl: (dl != "NULL").then(|| dl.to_owned()),
                children: usize::try_from(int(1)?).map_err(|_| bad())?,
                translation: [int(3)?, int(4)?, int(5)?],
            })
        })
        .collect()
}

/// Parents of each joint, from the depth-first child counts.
fn parents(joints: &[Joint]) -> Option<Vec<Option<usize>>> {
    let mut parents = vec![None; joints.len()];
    // Stack of (joint, children still to visit).
    let mut stack: Vec<(usize, usize)> = Vec::new();
    for (i, j) in joints.iter().enumerate() {
        while let Some(&(_, 0)) = stack.last() {
            stack.pop();
        }
        match stack.last_mut() {
            Some((p, remaining)) => {
                parents[i] = Some(*p);
                *remaining -= 1;
            }
            None if i != 0 => return None,
            None => {}
        }
        stack.push((i, j.children));
    }
    stack.iter().all(|&(_, r)| r == 0).then_some(parents)
}

/// Names a joint after its display list, `<joint>_<species>_model`. The
/// species part is not always the model's own (`lrc_1` uses `Lfoot2_rcd_model`).
fn joint_name(dl: Option<&str>, index: usize) -> String {
    dl.and_then(|d| d.strip_suffix("_model"))
        .and_then(|d| d.rsplit_once('_'))
        .map_or_else(|| format!("joint {index}"), |(name, _)| name.to_owned())
}

fn bytes(file: &CFile, name: &str) -> Result<Vec<u8>, ImportError> {
    let ints = file
        .get(name)
        .and_then(|d| d.init.as_ints())
        .ok_or_else(|| malformed(file, format!("{name} is missing or not a byte list")))?;
    ints.into_iter()
        .map(|v| u8::try_from(v).map_err(|_| malformed(file, format!("{name} has non-byte {v}"))))
        .collect()
}

fn ci4_image(
    file: &CFile,
    name: &str,
    data: &[u8],
    size: UVec2,
) -> Result<IndexedImage, ImportError> {
    let pixels = gx::decode_ci4(data, size.x, size.y).map_err(|source| ImportError::Gx {
        name: name.to_owned(),
        source,
    })?;
    IndexedImage::new(size, pixels).map_err(|e| malformed(file, e.to_string()))
}

pub(crate) fn build_project(
    model_file: &CFile,
    tex_file: &CFile,
    pose_file: &CFile,
    v: &VillagerRef,
) -> Result<Project, ImportError> {
    let model_name = &v.model;
    let model_err = |problem: String| ImportError::Model {
        model: model_name.clone(),
        problem,
    };
    let joints = joints(model_file, model_name)?;
    let parents = parents(&joints)
        .filter(|p| !p.is_empty())
        .ok_or_else(|| model_err("joint child counts do not form a tree".into()))?;

    let vertex_array = format!("{model_name}_v");
    let raw_vertices: Vec<RawVtx> = model_file
        .get(&vertex_array)
        .and_then(|d| d.init.as_list())
        .ok_or_else(|| malformed(model_file, format!("{vertex_array} is missing")))?
        .iter()
        .enumerate()
        .map(|(i, init)| {
            RawVtx::from_init(init)
                .ok_or_else(|| malformed(model_file, format!("{vertex_array}[{i}] is not a Vtx")))
        })
        .collect::<Result<_, _>>()?;
    // emu64 transforms flag 0 ("shared") vertices by the matrix current when
    // they load, and flag 1 ("non-shared") vertices by the matrix current when
    // they are drawn. The game loads seam vertices with flag 0 and a joint's
    // own vertices with flag 1.
    if let Some((i, v)) = raw_vertices.iter().enumerate().find(|(_, v)| v.flag > 1) {
        return Err(model_err(format!(
            "{vertex_array}[{i}] has flag {}; only flags 0 and 1 are supported",
            v.flag
        )));
    }

    // Interpret every joint's display list.
    let mut dl_meshes = Vec::with_capacity(joints.len());
    for (i, j) in joints.iter().enumerate() {
        let Some(dl) = &j.dl else {
            dl_meshes.push(None);
            continue;
        };
        let list = model_file
            .get(dl)
            .and_then(|d| d.init.as_list())
            .ok_or_else(|| malformed(model_file, format!("display list {dl} is missing")))?;
        let mesh = gbi::interpret(list, &vertex_array, raw_vertices.len()).map_err(|source| {
            ImportError::DisplayList {
                model: model_name.clone(),
                joint: i,
                dl: dl.clone(),
                source,
            }
        })?;
        dl_meshes.push(Some(mesh));
    }
    let slots = gbi::matrix_slots(&joints.iter().map(|j| j.dl.is_some()).collect::<Vec<_>>());

    // Textures, one per distinct source.
    let mut loads: BTreeMap<TexSource, UVec2> = BTreeMap::new();
    for mesh in dl_meshes.iter().flatten() {
        for t in &mesh.triangles {
            let size = UVec2::new(t.state.tex.width, t.state.tex.height);
            if let Some(prev) = loads.insert(t.state.tex.source, size)
                && prev != size
            {
                return Err(model_err(format!(
                    "{} texture is loaded as both {prev} and {size}",
                    t.state.tex.source
                )));
            }
        }
    }
    let palette_ints = tex_file
        .get(&v.palette)
        .and_then(|d| d.init.as_ints())
        .ok_or_else(|| malformed(tex_file, format!("{} is missing", v.palette)))?;
    let palette = Palette::from_colors(palette_ints.iter().map(|&c| gx::decode_rgb5a3(c as u16)))
        .map_err(|e| malformed(tex_file, e.to_string()))?;
    let tmem = bytes(tex_file, &v.tmem)?;

    let mut textures = Vec::new();
    let mut texture_ids: HashMap<TexSource, TextureId> = HashMap::new();
    // Export packs body textures in offset order from 0, and a texture-only
    // export must land each where the model loads it, so imports need that
    // layout. Sources iterate in offset order.
    let mut body_end = 0u32;
    for (&source, &size) in &loads {
        let texture = match source {
            TexSource::Eye | TexSource::Mouth => {
                let (names, slot) = if source == TexSource::Eye {
                    (&v.eyes, SLOT_EYES)
                } else {
                    (&v.mouths, SLOT_MOUTH)
                };
                let variants = names
                    .iter()
                    .enumerate()
                    .map(|(k, name)| {
                        let img = ci4_image(tex_file, name, &bytes(tex_file, name)?, size)?;
                        Ok(Variant::imported(format!("{}", k + 1), img))
                    })
                    .collect::<Result<Vec<_>, ImportError>>()?;
                Texture::painted(slot, Slot(slot.into()), size, variants)?
            }
            TexSource::Clothing => Texture::external(
                SLOT_CLOTHING,
                Slot(SLOT_CLOTHING.into()),
                RgbaImage::filled(size, CLOTHING_PREVIEW),
            ),
            TexSource::Body { offset } => {
                let len = gx::ci4_len(size.x, size.y) as u32;
                let end = offset.checked_add(len).ok_or_else(|| {
                    model_err(format!("body texture offset {offset:#x} is out of range"))
                })?;
                if offset != body_end {
                    return Err(model_err(format!(
                        "a body texture starts at {offset:#x}, not {body_end:#x}; only body textures packed from 0 without gaps or overlaps are supported"
                    )));
                }
                body_end = end;
                let data = tmem.get(offset as usize..end as usize).ok_or_else(|| {
                    malformed(
                        tex_file,
                        format!("{} is shorter than {end:#x} bytes", v.tmem),
                    )
                })?;
                let name = format!("{SLOT_BODY} {offset:#05x}");
                let img = ci4_image(tex_file, &name, data, size)?;
                Texture::painted(
                    name,
                    Slot(SLOT_BODY.into()),
                    size,
                    [Variant::imported("1", img)],
                )?
            }
        };
        texture_ids.insert(source, TextureId(textures.len() as u32));
        textures.push(texture);
    }

    // Nodes and meshes.
    let mut model = Model::new(
        joint_name(joints[0].dl.as_deref(), 0),
        translation(&joints[0]),
    );
    for (i, j) in joints.iter().enumerate().skip(1) {
        let parent = NodeId(parents[i].expect("non-root joints have parents") as u32);
        let id = model.add_child(parent, joint_name(j.dl.as_deref(), i), translation(j));
        debug_assert_eq!(id.index(), i);
    }
    let mut materials: Vec<Material> = Vec::new();
    let mut material_ids: HashMap<DrawState, MaterialId> = HashMap::new();
    for (i, dl_mesh) in dl_meshes.iter().enumerate() {
        let Some(dl_mesh) = dl_mesh else { continue };
        let mut mesh = Mesh::default();
        let mut local: HashMap<usize, (u32, Option<u32>)> = HashMap::new();
        for t in &dl_mesh.triangles {
            let material = *material_ids.entry(t.state).or_insert_with(|| {
                materials.push(Material {
                    texture: texture_ids[&t.state.tex.source],
                    wrap: t.state.tex.wrap,
                    alpha: t.state.alpha,
                    double_sided: t.state.double_sided,
                    tint: t.state.tint,
                });
                MaterialId(materials.len() as u32 - 1)
            });
            let size = Vec2::new(t.state.tex.width as f32, t.state.tex.height as f32);
            let mut corners = [Corner {
                vertex: 0,
                uv: Vec2::ZERO,
            }; 3];
            for (c, used) in corners.iter_mut().zip(t.vertices) {
                if raw_vertices[used.index].flag == 1 && used.matrix != t.draw_matrix {
                    return Err(model_err(format!(
                        "joint {i}: {vertex_array}[{}] is transformed when drawn, but is drawn under a different matrix than it was loaded under",
                        used.index
                    )));
                }
                let followed = match used.matrix {
                    None => i,
                    Some(slot) => *slots.get(&slot).ok_or_else(|| {
                        model_err(format!("joint {i} loads unknown matrix slot {slot}"))
                    })?,
                };
                let follows = (followed != i).then_some(NodeId(followed as u32));
                let (index, prev) = *local.entry(used.index).or_insert_with(|| {
                    let raw = raw_vertices[used.index];
                    mesh.vertices.push(Vertex {
                        position: Vec3::from(raw.pos.map(f32::from)),
                        normal: Vec3::from(raw.normal.map(|n| f32::from(n) / 127.0)),
                        follows,
                    });
                    (mesh.vertices.len() as u32 - 1, follows.map(|n| n.0))
                });
                if prev != follows.map(|n| n.0) {
                    return Err(model_err(format!(
                        "vertex {} is loaded under two different joint matrices",
                        used.index
                    )));
                }
                let raw = raw_vertices[used.index];
                *c = Corner {
                    vertex: index,
                    uv: Vec2::new(f32::from(raw.st[0]), f32::from(raw.st[1])) / 32.0 / size,
                };
            }
            mesh.triangles.push(Triangle { corners, material });
        }
        model.node_mut(NodeId(i as u32)).mesh = Some(mesh);
    }

    // Display pose from the shared idle animation.
    let pose = anim::sample(pose_file, POSE_ANIMATION, joints.len(), 1.0)?.pose();

    let mut target = ExportTarget::new(TARGET);
    target
        .options
        .insert(OPTION_MODEL.to_owned(), model_name.clone());
    target
        .options
        .insert(OPTION_TEXTURE_SET.to_owned(), v.texture_set.clone());
    Ok(Project::new(
        target, palette, model, textures, materials, pose,
    )?)
}

fn translation(j: &Joint) -> Transform {
    Transform::from_translation(Vec3::from(j.translation.map(|v| v as f32)))
}

/// Special NPC models the importer refuses: unsupported combiners or
/// commands (fob, gst, hem) and a custom-design eye palette slot (mka).
#[cfg(test)]
pub(crate) const SPECIAL_NPC_MODELS: [&str; 4] = ["fob_1", "gst_1", "hem_1", "mka_1"];

#[cfg(test)]
mod tests {
    use super::*;

    fn joint(children: usize) -> Joint {
        Joint {
            dl: None,
            children,
            translation: [0; 3],
        }
    }

    #[test]
    fn parents_follow_depth_first_child_counts() {
        // 0 -> {1 -> {2}, 3}
        let js = [joint(2), joint(1), joint(0), joint(0)];
        assert_eq!(parents(&js), Some(vec![None, Some(0), Some(1), Some(0)]));
    }

    #[test]
    fn joints_must_be_drawn_opaque() {
        let table = |flag: &str| {
            CFile::parse_str(
                Path::new("m.c"),
                &format!(
                    "cKF_Joint_R_c tbl[] = {{ {{ NULL, 0, {flag}, 0, 0, 0 }} }};
                     cKF_Skeleton_R_c cKF_bs_r_m_1 = {{ 1, 0, tbl }};"
                ),
            )
            .unwrap()
        };
        assert!(joints(&table("cKF_JOINT_FLAG_DISP_OPA"), "m_1").is_ok());
        assert!(joints(&table("cKF_JOINT_FLAG_DISP_XLU"), "m_1").is_err());
    }

    #[test]
    fn parents_reject_inconsistent_counts() {
        assert_eq!(parents(&[joint(2), joint(0)]), None);
        assert_eq!(parents(&[joint(0), joint(0)]), None);
    }

    /// Parses every model source in a decomp checkout named by
    /// `MINT_AC_DECOMP`, without extracted assets, and checks that only the
    /// known special NPCs are refused.
    #[test]
    #[ignore = "needs an ac-decomp checkout in MINT_AC_DECOMP"]
    fn all_model_sources_interpret() {
        let root = PathBuf::from(std::env::var("MINT_AC_DECOMP").expect("MINT_AC_DECOMP"));
        let dir = root.join("src/data/npc/model/mdl");
        let mut refused = BTreeMap::new();
        let mut count = 0;
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let model = path.file_stem().unwrap().to_str().unwrap().to_owned();
            let text: String = std::fs::read_to_string(&path)
                .unwrap()
                .lines()
                .filter(|l| !l.trim_start().starts_with("#include"))
                .fold(String::new(), |mut s, l| {
                    s.push_str(l);
                    s.push('\n');
                    s
                });
            let file = CFile::parse_str(&path, &text).unwrap();
            count += 1;
            let js = match joints(&file, &model) {
                Ok(js) => js,
                Err(e) => {
                    refused.insert(model.clone(), e.to_string());
                    continue;
                }
            };
            assert!(parents(&js).is_some(), "{model}");
            // Export relies on every model sharing this skeleton.
            assert_eq!(
                js.iter().map(|j| j.children).collect::<Vec<_>>(),
                crate::VILLAGER_JOINT_CHILDREN.map(usize::from),
                "{model}"
            );
            for j in &js {
                let Some(dl) = &j.dl else { continue };
                let list = file.get(dl).unwrap().init.as_list().unwrap();
                if let Err(e) = gbi::interpret(list, &format!("{model}_v"), usize::MAX / 2) {
                    refused
                        .entry(model.clone())
                        .or_insert_with(|| format!("{dl}: {e}"));
                }
            }
        }
        eprintln!("{count} models; refused: {refused:#?}");
        assert_eq!(count, 72);
        let refused: Vec<_> = refused.keys().map(String::as_str).collect();
        assert_eq!(refused, SPECIAL_NPC_MODELS);
    }

    #[test]
    #[ignore = "needs an ac-decomp checkout in MINT_AC_DECOMP"]
    fn villager_table_and_pose_parse() {
        let root = PathBuf::from(std::env::var("MINT_AC_DECOMP").expect("MINT_AC_DECOMP"));
        let table = CFile::read(&root.join(DRAW_DATA_FILE), &[]).unwrap();
        let villagers = parse_villagers(&table).unwrap();
        eprintln!("{} entries with texture sets", villagers.len());
        let cat = villagers.iter().find(|v| v.texture_set == "cat_2").unwrap();
        assert_eq!(cat.model, "cat_1");
        assert_eq!(cat.eyes.len(), 8);
        assert_eq!(cat.mouths.len(), 6);

        assert!(
            villagers[..VILLAGER_COUNT]
                .iter()
                .all(|v| v.species().is_some())
        );
        let grow = CFile::read(&root.join(GROW_FILE), &[]).unwrap();
        let grow = ident_list(&grow.get(GROW_LIST).unwrap().init).unwrap();
        assert!(grow.len() >= VILLAGER_COUNT);
        assert_eq!(grow.iter().filter(|g| *g == GROW_ISLANDER).count(), 18);

        let pose = CFile::read(&root.join(POSE_FILE), &[]).unwrap();
        let rotations = anim::sample(&pose, POSE_ANIMATION, 26, 1.0)
            .unwrap()
            .rotations;
        assert_eq!(rotations.len(), 26);
        eprintln!("{rotations:?}");
    }

    #[test]
    #[ignore = "needs an ac-decomp checkout in MINT_AC_DECOMP"]
    fn every_animation_loads() {
        let root = PathBuf::from(std::env::var("MINT_AC_DECOMP").expect("MINT_AC_DECOMP"));
        // The sources alone, built or not.
        let decomp = Decomp {
            root,
            version: "GAFE01_00".into(),
        };
        let names = decomp.animations().unwrap();
        assert_eq!(names.len(), 244);
        // Poses a tick (half a frame) apart: walk1 loops over 17 frames, the
        // last repeating the first; happy1 plays its 11 once.
        assert_eq!(decomp.animation("walk1").unwrap().frames().len(), 32);
        assert_eq!(decomp.animation("happy1").unwrap().frames().len(), 21);
        for name in &names {
            let a = decomp
                .animation(name)
                .unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(&a.name, name);
        }
    }

    #[test]
    fn species_come_from_model_prefixes() {
        let mut v = parse_villagers(
            &CFile::parse_str(
                Path::new("t.c"),
                "aNPC_draw_data_c npc_draw_data_tbl[] = {
                    { 0, 0, &cKF_bs_r_cat_1, { cat_2_tmem_txt, cat_2_pal, { NULL }, { NULL } } },
                };",
            )
            .unwrap(),
        )
        .unwrap()
        .remove(0);
        assert_eq!(v.species(), Some("Cat"));
        assert!(v.is_villager() && !v.is_unused());
        v.model = "end_1".into();
        v.index = VILLAGER_COUNT;
        assert_eq!(v.species(), None);
        assert!(!v.is_villager() && v.is_unused());
    }

    #[test]
    fn joint_names_come_from_display_lists() {
        assert_eq!(joint_name(Some("head_cat_model"), 24), "head");
        assert_eq!(joint_name(Some("Lfoot2_rcd_model"), 4), "Lfoot2");
        assert_eq!(joint_name(None, 5), "joint 5");
    }
}

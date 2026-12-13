//! The application window: menus, the Model View beside the Texture View
//! with its painting controls, the dock of palette, layers, and stamps, and
//! dialogs.

use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::time::Instant;

use eframe::egui::{self, Color32, Key, KeyboardShortcut, Modifiers, Sense};
use eframe::egui_wgpu;
use glam::{Vec2, Vec3};
use mint_ac::{Decomp, VillagerRef};
use mint_core::model_file::{self, ModelFileError, ModelFilePath};
use mint_core::{
    Layer, LayerKind, NonEmpty, PaletteIndex, Project, Stamp, Texture, TextureContent, TextureId,
    VariantRef,
};

use crate::animations::{AnimationPicker, Pick};
use crate::camera::Orbit;
use crate::editor::Editor;
use crate::icons::{self, Icon};
use crate::model_view::{Mode, ModelView, Playback};
use crate::panels::{self, Target};
use crate::picker::{self, Gpu, Picker};
use crate::previews::{Previews, thumbnail};
use crate::render::{Ghost, ModelCallback, Renderer, SceneData};
use crate::scene;
use crate::stamps::{self, Choice, Library, Placing};
use crate::surface::Surface;
use crate::texture_view::{self, Canvas, Frame, ModelPointer, Paint, Selection, TextureView, Tool};
use crate::watch::{self, Watch};

const UNDO: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::Z);
const REDO: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::Z);
const SAVE: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::S);
const DUPLICATE: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::D);
const REDO_Y: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::Y);

const WARNING: Color32 = Color32::from_rgb(255, 170, 90);
const ERROR: Color32 = Color32::from_rgb(255, 110, 110);

/// Why the model file commands are disabled.
const NO_MODEL_FILE: &str = "Send the model to a model file first";

/// Shown in place of the views while no project is open.
const NOTHING_OPEN: &str =
    "Use the File menu to open a project, or to open a decomp and import a villager.";

/// Size of a texture's or variant's thumbnail above the Texture View.
const THUMBNAIL: egui::Vec2 = egui::vec2(40.0, 32.0);

/// Height of the mode selector above the Model View.
const MODE_BAR_HEIGHT: f32 = 28.0;

/// Width of the tool strip at the Texture View's left.
const TOOLS_WIDTH: f32 = 36.0;

/// Size of a stamp's thumbnail in the Stamp Library.
const STAMP_THUMBNAIL: egui::Vec2 = egui::vec2(48.0, 40.0);

/// Most height the Stamp Library's thumbnails take before they scroll.
const STAMPS_HEIGHT: f32 = 150.0;

/// Most height the stamp colors dialog's description and rows take before
/// they scroll.
const STAMP_COLORS_HEIGHT: f32 = 360.0;
/// Height of the stamp colors dialog without its description and rows,
/// which the window keeps room for.
const STAMP_COLORS_ROOM: f32 = 180.0;

pub struct Options {
    pub decomp: Option<PathBuf>,
    /// Game version the decomp was built for, such as `GAFE01_00`.
    pub game_version: String,
    /// A project directory to open.
    pub project: Option<PathBuf>,
}

/// The open project and how it is shown.
struct Doc {
    editor: Editor,
    /// Variant shown for each texture.
    variants: Vec<usize>,
    /// Texture shown in the Texture View; `None` when there are none.
    selected: Option<TextureId>,
    selection: Selection,
    previews: Previews,
    /// The layer name being typed in the layer list.
    rename: Option<panels::Rename>,
    scene: Arc<SceneData>,
    /// The scene's surface, for the pointer in the Model View.
    surface: Surface,
    /// What `scene` was built from.
    scene_for: (u64, Vec<usize>),
    /// Whether the project could export now, as of an editor generation.
    check: Option<(u64, Ready)>,
    /// Follows the editor's model file, when it has one.
    watch: Watch,
}

impl Doc {
    /// A document for `project`. Its scene is the `generation`th built, and
    /// its surface finds cutout edges as a view sampling textures `smooth`ly
    /// or not shows them.
    fn new(
        project: Project,
        path: Option<PathBuf>,
        model_file: Option<ModelFilePath>,
        generation: u64,
        smooth: bool,
    ) -> Self {
        let variants = vec![0; project.textures().len()];
        let selected = project
            .textures()
            .iter()
            .position(|t| matches!(t.content(), TextureContent::Painted(_)))
            .or_else(|| (!project.textures().is_empty()).then_some(0))
            .map(|i| TextureId(i as u32));
        let scene = Arc::new(SceneData::new(&project, &variants, generation));
        let selection = selected.map_or_else(Selection::default, |texture| {
            Selection::top(
                &project,
                VariantRef {
                    texture,
                    variant: 0,
                },
            )
        });
        let watch = Watch::new(model_file.as_ref().and_then(|m| watch::stamp(m.as_path())));
        Self {
            editor: Editor::new(project, path, model_file),
            scene_for: (0, variants.clone()),
            variants,
            selected,
            selection,
            previews: Previews::default(),
            rename: None,
            surface: Surface::new(scene.clone(), smooth),
            scene,
            check: None,
            watch,
        }
    }

    /// Rebuilds the scene if the project or the variants shown changed. The
    /// surface follows the scene, except while `dragging`, so a drag meets
    /// the surface as it was when it began. `generation` counts rebuilds;
    /// `smooth` is whether the view samples textures smoothly.
    fn refresh_scene(&mut self, generation: &mut u64, smooth: bool, dragging: bool) {
        if self.scene_stale() {
            let key = (self.editor.generation(), self.variants.clone());
            *generation += 1;
            self.scene = Arc::new(SceneData::new(
                self.editor.project(),
                &self.variants,
                *generation,
            ));
            self.scene_for = key;
        }
        let surface = &self.surface;
        let stale = !Arc::ptr_eq(surface.scene(), &self.scene) || surface.smooth() != smooth;
        if stale && !dragging {
            self.surface = Surface::new(self.scene.clone(), smooth);
        }
    }

    /// Whether the project or the variants shown changed since the scene
    /// was built.
    fn scene_stale(&self) -> bool {
        self.scene_for.0 != self.editor.generation() || self.scene_for.1 != self.variants
    }

    /// Reads the meshes of the model file at `path` into the project, as
    /// one undo step, and returns whether they changed.
    fn read_model_file(&mut self, path: &ModelFilePath) -> Result<bool, String> {
        // Before reading, so a change while it reads is read again.
        self.watch.known(watch::stamp(path.as_path()));
        let generation = self.editor.generation();
        let meshes = model_file::read(self.editor.project(), path, mint_ac::MODEL_FILE_UNITS)
            .map_err(|e| e.to_string())?;
        self.editor
            .edit(|p| p.set_meshes(meshes))
            .map_err(|e| e.to_string())?;
        Ok(self.editor.generation() != generation)
    }

    /// The painted variant shown in the Texture View, if any.
    fn variant(&self) -> Option<VariantRef> {
        let t = self.selected?;
        let painted = !self.editor.project().texture(t).variants().is_empty();
        painted.then(|| VariantRef {
            texture: t,
            variant: self.variants[t.index()],
        })
    }

    /// Undoes the last step. Picks are dropped, since shapes may have moved
    /// between the indices they name.
    fn undo(&mut self) {
        self.editor.undo();
        self.selection.shapes.clear();
        self.selection.anchor = None;
    }

    fn redo(&mut self) {
        self.editor.redo();
        self.selection.shapes.clear();
        self.selection.anchor = None;
    }

    fn name(&self) -> String {
        if let Some(p) = self.editor.path() {
            return p.file_name().map_or_else(
                || p.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            );
        }
        mint_ac::imported_from(self.editor.project())
            .map_or_else(|_| "untitled".into(), |i| i.texture_set.to_owned())
    }
}

/// An action waiting for the user to confirm it.
enum Confirm {
    /// Replace unsaved changes with another project.
    Discard(Replace),
    /// Overwrite the texture set's source file in the decomp.
    ReplaceTextureSet(mint_ac::TextureExport, PathBuf),
    /// Overwrite the model's source file in the decomp.
    ReplaceModel(mint_ac::Export, PathBuf),
    /// Replace an earlier export of a new villager's mod, in its folder,
    /// which holds what the last string says.
    ReplaceMod(mint_ac::ModExport, PathBuf, String),
    /// Save into a folder that holds another project.
    SaveOver(PathBuf),
    /// Remove a stamp from the library.
    DeleteStamp(String),
}

/// The texture-only export of a project to the texture set it was imported
/// from.
fn export_texture_set(project: &Project) -> Result<mint_ac::TextureExport, String> {
    mint_ac::imported_from(project)
        .and_then(|i| mint_ac::export_textures(project, i.texture_set))
        .map_err(|e| e.to_string())
}

/// The export of a project to the model and texture set it was imported
/// from.
fn export_model(project: &Project) -> Result<mint_ac::Export, String> {
    mint_ac::imported_from(project)
        .and_then(|i| mint_ac::export(project, i.model, i.texture_set))
        .map_err(|e| e.to_string())
}

/// Whether a project can export, or why not.
#[derive(Clone)]
enum Ready {
    /// Its model and texture set.
    All,
    /// Only its texture set, for the model as it is in the decomp; the
    /// model can't export, for this reason.
    TextureSet(String),
    /// Nothing, for this reason.
    Nothing(String),
    /// A new villager's mod, rather than the decomp's own sources, or why
    /// it can't export.
    Mod(Result<(), String>),
}

/// Why a new villager's project doesn't replace the decomp's sources.
const MAKES_NEW_VILLAGER: &str = "This project makes a new villager, which exports as a mod";

impl Ready {
    fn of(project: &Project) -> Self {
        match mint_ac::NewVillager::of(project) {
            Ok(None) => {}
            Ok(Some(v)) => {
                // The export of a model of its own, which covers its
                // textures; whether it reuses its base villager's model
                // instead takes the decomp to tell.
                let stem = v.mod_name.symbol_stem();
                return Self::Mod(
                    mint_ac::export(project, &stem, &stem)
                        .map(drop)
                        .map_err(|e| e.to_string()),
                );
            }
            Err(e) => return Self::Nothing(e.to_string()),
        }
        // The model's export holds the texture set's, so the texture set
        // alone is tried only when it fails.
        match export_model(project) {
            Ok(_) => Self::All,
            Err(model) => match export_texture_set(project) {
                Ok(_) => Self::TextureSet(model),
                Err(e) => Self::Nothing(e),
            },
        }
    }

    /// Why the texture set can't export, if it can't.
    fn texture_set_problem(&self) -> Option<&str> {
        match self {
            Self::All | Self::TextureSet(_) => None,
            Self::Nothing(e) => Some(e),
            Self::Mod(_) => Some(MAKES_NEW_VILLAGER),
        }
    }

    /// Why the model can't export, if it can't.
    fn model_problem(&self) -> Option<&str> {
        match self {
            Self::All => None,
            Self::TextureSet(e) | Self::Nothing(e) => Some(e),
            Self::Mod(_) => Some(MAKES_NEW_VILLAGER),
        }
    }
}

/// The line at the bottom of the window: the last thing done or what
/// went wrong.
enum Status {
    Info(String),
    Error(String),
    /// Why an edit was refused, shown until the project next changes (by
    /// an edit, undo, or redo) from `generation`, the editor's then.
    Refused {
        message: String,
        generation: u64,
    },
}

/// The one dialog open over the window.
enum Dialog {
    Confirm(Confirm),
    /// The decomp checkout and game version to open, as typed so far.
    OpenDecomp {
        path: String,
        version: String,
    },
    /// A new villager's settings, as typed so far.
    Villager(VillagerForm),
    /// The name of a new stamp of the picked shapes, as typed so far.
    SaveStamp {
        name: String,
        stamp: Stamp,
    },
    /// A stamp's new name, as typed so far.
    RenameStamp {
        from: String,
        name: String,
    },
    /// What each color of the stamp being placed becomes, as chosen so far.
    StampColors {
        choices: Vec<Choice>,
    },
}

/// The settings of a new villager, as typed in its dialog.
struct VillagerForm {
    mod_name: String,
    slot: String,
    name: String,
    catchphrase: String,
    personality: mint_ac::Personality,
    /// The slots other mods in the decomp take, with their names.
    taken: Vec<(mint_ac::VillagerSlot, String)>,
}

impl VillagerForm {
    fn parse(&self) -> Result<mint_ac::NewVillager, String> {
        let villager = mint_ac::NewVillager {
            mod_name: mint_ac::ModName::new(self.mod_name.trim()).map_err(|e| e.to_string())?,
            slot: mint_ac::VillagerSlot::parse(&self.slot).map_err(|e| e.to_string())?,
            name: mint_ac::GameText::new("name", &self.name).map_err(|e| e.to_string())?,
            catchphrase: mint_ac::GameText::new("catchphrase", &self.catchphrase)
                .map_err(|e| e.to_string())?,
            personality: self.personality,
        };
        mint_ac::check_slot(&self.taken, &villager).map_err(|e| e.to_string())?;
        Ok(villager)
    }
}

/// A mod name made from `text`, such as a project's folder name: lowercase,
/// with anything else C names don't allow made `_`.
fn mod_name_from(text: &str) -> String {
    let name: String = text
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    if name.starts_with(|c: char| c.is_ascii_lowercase()) {
        name
    } else {
        format!("v{name}")
    }
}

/// A texture's name and pixel size.
fn texture_label(texture: &Texture) -> String {
    let size = texture.size();
    let external = matches!(texture.content(), TextureContent::External { .. });
    format!(
        "{} {}×{}{}",
        texture.name,
        size.x,
        size.y,
        if external { " (external)" } else { "" }
    )
}

/// A dim label after a row of thumbnails, kept in one piece when the row
/// wraps.
fn caption(ui: &mut egui::Ui, text: String) {
    ui.add(egui::Label::new(egui::RichText::new(text).weak()).extend());
}

fn tool_icon(tool: Tool) -> Icon {
    match tool {
        Tool::Select => Icon::MousePointer2,
        Tool::Pen => Icon::PenTool,
        Tool::Brush => Icon::Brush,
        Tool::Ellipse => Icon::Circle,
        Tool::Rectangle => Icon::Square,
        Tool::Pencil => Icon::Pencil,
        Tool::Eraser => Icon::Eraser,
        Tool::Fill => Icon::PaintBucket,
        Tool::Stamp => Icon::Stamp,
    }
}

/// The Model View's Ghost Cursor at texture point `at` for `tool`: the ring
/// it paints in, or the bounds of the stamp it would place there.
fn ghost(
    tool: Tool,
    paint: Paint,
    placing: Option<&Placing>,
    texture: TextureId,
    at: Vec2,
) -> Option<Ghost> {
    if tool == Tool::Stamp {
        let stamp = &placing?.stamp;
        let (min, max) = stamp.bounds();
        return Some(Ghost {
            texture,
            center: stamp.offset(at) + (min + max) / 2.0,
            half: (max - min) / 2.0,
            radius: 0.0,
        });
    }
    let radius = texture_view::footprint(tool, paint)?;
    Some(Ghost {
        texture,
        center: at,
        half: Vec2::ZERO,
        radius,
    })
}

/// Opens `dir` in the desktop's file manager. The opener keeps running, and
/// `failed` gets why if it then exits with an error.
fn open_folder(
    ctx: &egui::Context,
    dir: &Path,
    failed: mpsc::Sender<String>,
) -> Result<(), String> {
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let child = std::process::Command::new(opener)
        .arg(dir)
        .spawn()
        .map_err(|e| format!("Couldn't open {} with {opener}: {e}", dir.display()))?;
    // Reaped once it exits, usually as soon as it hands the folder over.
    let (ctx, dir) = (ctx.clone(), dir.to_owned());
    std::thread::spawn(move || {
        let mut child = child;
        let why = match child.wait() {
            Ok(status) if status.success() => return,
            Ok(status) => format!("{opener} couldn't open {}: {status}", dir.display()),
            Err(e) => format!("{opener} couldn't open {}: {e}", dir.display()),
        };
        let _ = failed.send(why);
        ctx.request_repaint();
    });
    Ok(())
}

/// Gives a dialog's first text field the keyboard while nothing else has it,
/// so the dialog opens ready for typing.
fn focus_if_none(ui: &egui::Ui, field: &egui::Response) {
    if ui.memory(|m| m.focused().is_none()) {
        field.request_focus();
    }
}

/// Whether Enter was pressed in a text field.
fn entered(ui: &egui::Ui, field: &egui::Response) -> bool {
    field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
}

/// Shows a dialog with `body`, a button for `action`, which `enabled`
/// allows, and Cancel. `body` returns whether it asks for the action itself,
/// as by Enter in its text field. Returns whether the action was chosen, once
/// the dialog is answered; Escape or a click outside cancels.
fn modal(
    ctx: &egui::Context,
    title: &str,
    action: &str,
    enabled: bool,
    body: impl FnOnce(&mut egui::Ui) -> bool,
) -> Option<bool> {
    let mut choice = None;
    let modal = egui::Modal::new(egui::Id::unique("dialog")).show(ctx, |ui| {
        ui.heading(title);
        if body(ui) && enabled {
            choice = Some(true);
        }
        ui.horizontal(|ui| {
            if ui.add_enabled(enabled, egui::Button::new(action)).clicked() {
                choice = Some(true);
            }
            if ui.button("Cancel").clicked() {
                choice = Some(false);
            }
        });
    });
    if choice.is_none() && modal.should_close() {
        choice = Some(false);
    }
    choice
}

/// Where a replacing project comes from.
enum Replace {
    Import(Box<VillagerRef>),
    Open(PathBuf),
    /// Close the window.
    Quit,
}

/// The View menu's settings.
struct ViewOptions {
    linear_filter: bool,
    show_uv: bool,
    /// Whether each view shows the Ghost Cursor where the pointer over the
    /// other meets the texture.
    ghost_cursor: bool,
}

pub struct App {
    /// The decomp checkout and game version last asked for.
    decomp_path: String,
    version: String,
    /// The open decomp, and its villagers to import.
    picker: Option<Picker>,
    /// The window's GPU, which also renders the picker's thumbnails.
    gpu: Option<Gpu>,
    doc: Option<Doc>,
    /// Counts scene rebuilds, so the renderer uploads each new one.
    generation: u64,
    model: ModelView,
    animations: AnimationPicker,
    view: ViewOptions,
    /// Where the pointer over the Model View, in Paint mode, meets the
    /// model this frame, for the Texture View's Ghost Cursor.
    model_ghost: Option<(TextureId, Vec2)>,
    /// The texture point under the pointer over the Texture View last
    /// frame, for the Model View's Ghost Cursor.
    texture_ghost: Option<(TextureId, Vec2)>,
    status: Option<Status>,
    /// Why the last edit in a panel or view was refused, moved into
    /// `status` after them.
    refusal: Option<String>,
    dialog: Option<Dialog>,
    texture_view: TextureView,
    tool: Tool,
    paint: Paint,
    library: Library,
    /// The stamp the Stamp tool places, once one is chosen.
    placing: Option<Placing>,
    /// Why opening the stamp folder failed, sent by the openers.
    opener_failed: (mpsc::Sender<String>, mpsc::Receiver<String>),
    /// The window title last set.
    title: String,
    /// Closing was confirmed, so unsaved changes no longer stop it.
    quitting: bool,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, options: Options) -> Self {
        if let Some(rs) = cc.wgpu_render_state.as_ref() {
            Renderer::install(rs);
        }
        let gpu = cc
            .wgpu_render_state
            .as_ref()
            .map(|rs| (rs.device.clone(), rs.queue.clone()));
        // A press anywhere else, a drag included, leaves a text field, so
        // keys and edits go where the pointer went.
        cc.egui_ctx.options_mut(|o| {
            o.input_options.surrender_focus_on = egui::SurrenderFocusOn::Presses;
        });
        icons::install(&cc.egui_ctx);
        let mut app = Self {
            decomp_path: options
                .decomp
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            version: options.game_version,
            picker: None,
            gpu,
            doc: None,
            generation: 0,
            model: ModelView::new(Orbit::framing(Vec3::splat(-1.0), Vec3::ONE)),
            animations: AnimationPicker::default(),
            view: ViewOptions {
                linear_filter: true,
                show_uv: true,
                ghost_cursor: true,
            },
            model_ghost: None,
            texture_ghost: None,
            status: None,
            refusal: None,
            dialog: None,
            texture_view: TextureView::default(),
            tool: Tool::Select,
            paint: Paint {
                color: PaletteIndex(0),
                fill: true,
                width: 1.0,
            },
            library: Library::new(stamps::default_dir()),
            placing: None,
            opener_failed: mpsc::channel(),
            title: String::new(),
            quitting: false,
        };
        if options.decomp.is_some() {
            app.open_decomp();
        }
        if let Some(dir) = options.project {
            app.open_project(&dir);
        }
        app.offer_import();
        app
    }

    fn fail(&mut self, error: impl Into<String>) {
        self.status = Some(Status::Error(error.into()));
    }

    fn tell(&mut self, message: impl Into<String>) {
        self.status = Some(Status::Info(message.into()));
    }

    fn ask(&mut self, confirm: Confirm) {
        self.dialog = Some(Dialog::Confirm(confirm));
    }

    fn open_decomp(&mut self) {
        self.status = None;
        let result = Decomp::open(self.decomp_path.trim(), self.version.trim())
            .and_then(|d| Picker::new(d, self.gpu.clone()));
        match result {
            Ok(picker) => self.picker = Some(picker),
            Err(e) => {
                self.picker = None;
                self.fail(e.to_string());
            }
        }
    }

    fn decomp(&self) -> Option<&Decomp> {
        self.picker.as_ref().map(Picker::decomp)
    }

    /// Opens the picker when nothing is open yet, since importing is then
    /// the next step.
    fn offer_import(&mut self) {
        if self.doc.is_none()
            && let Some(picker) = &mut self.picker
        {
            picker.open();
        }
    }

    fn set_doc(
        &mut self,
        project: Project,
        path: Option<PathBuf>,
        model_file: Option<ModelFilePath>,
    ) {
        self.generation += 1;
        let doc = Doc::new(
            project,
            path,
            model_file,
            self.generation,
            self.view.linear_filter,
        );
        self.model.camera = Orbit::framing(doc.scene.mesh.bounds_min, doc.scene.mesh.bounds_max);
        self.texture_view = TextureView::default();
        self.paint.color = PaletteIndex(0);
        self.doc = Some(doc);
    }

    fn dirty(&self) -> bool {
        self.doc.as_ref().is_some_and(|d| d.editor.dirty())
    }

    /// Runs `replace` now, or asks first when it would lose changes.
    fn replace(&mut self, replace: Replace, ctx: &egui::Context) {
        if self.dirty() {
            self.ask(Confirm::Discard(replace));
        } else {
            self.do_replace(replace, ctx);
        }
    }

    fn do_replace(&mut self, replace: Replace, ctx: &egui::Context) {
        match replace {
            Replace::Import(v) => self.import(&v),
            Replace::Open(dir) => self.open_project(&dir),
            Replace::Quit => {
                self.quitting = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    fn import(&mut self, v: &VillagerRef) {
        self.status = None;
        let Some(decomp) = self.decomp() else {
            return;
        };
        // The scene is checked here and rebuilt for the open document.
        match picker::import(decomp, v) {
            Ok((project, _)) => {
                self.set_doc(project, None, None);
                if let Some(picker) = &mut self.picker {
                    picker.imported(v);
                }
            }
            // The picker stays open, to pick another.
            Err(e) => self.fail(format!("Couldn't import {}: {e}", v.texture_set)),
        }
    }

    fn open_project(&mut self, dir: &Path) {
        self.status = None;
        match mint_core::file::load(dir) {
            Ok(loaded) => {
                self.set_doc(loaded.project, Some(dir.to_owned()), loaded.model_file);
                // A model file changed since the last save, as in Blender
                // while the project was closed, is read once it settles.
                let modified = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
                let saved = modified(&dir.join(mint_core::file::PROJECT_FILE));
                if let Some(doc) = &mut self.doc
                    && let Some(m) = doc.editor.model_file()
                    && modified(m.as_path()) > saved
                {
                    doc.watch = Watch::new(None);
                }
                self.tell(format!("Opened {}", dir.display()));
            }
            Err(e) => self.fail(e.to_string()),
        }
    }

    /// Saves to the project's folder, or asks for one.
    fn save(&mut self) {
        let Some(path) = self.doc.as_ref().and_then(|d| d.editor.path().cloned()) else {
            self.save_as();
            return;
        };
        self.save_to(path);
    }

    fn save_as(&mut self) {
        let Some(dir) = rfd::FileDialog::new()
            .set_title("Save project to folder")
            .pick_folder()
        else {
            return;
        };
        let current = self.doc.as_ref().and_then(|d| d.editor.path());
        if dir.join(mint_core::file::PROJECT_FILE).exists() && current != Some(&dir) {
            self.ask(Confirm::SaveOver(dir));
        } else {
            self.save_to(dir);
        }
    }

    /// Saves to `dir`, and rewrites the model file's images, so another
    /// program reloading them shows the paint as saved.
    fn save_to(&mut self, dir: PathBuf) {
        let Some(doc) = &mut self.doc else { return };
        let project = doc.editor.project();
        if let Err(e) = mint_core::file::save(project, doc.editor.model_file(), &dir) {
            self.fail(e.to_string());
            return;
        }
        let saved = format!("Saved {}", dir.display());
        let images = doc
            .editor
            .model_file()
            .map(|m| model_file::write_images(project, m, &doc.variants));
        doc.editor.saved(dir);
        match images {
            None | Some(Ok(())) => self.tell(saved),
            // Reported, but saving succeeded.
            Some(Err(e @ ModelFileError::NoModelFile(_))) => self.tell(format!("{saved}; {e}")),
            Some(Err(e)) => self.fail(format!(
                "{saved}, but the model file's images couldn't be written: {e}"
            )),
        }
    }

    /// Asks where to send the model, starting at the model file it was last
    /// sent to.
    fn send_to_model_file(&mut self) {
        let Some(doc) = &self.doc else { return };
        let mut dialog = rfd::FileDialog::new()
            .set_title("Send to model file")
            .add_filter("glTF binary", &[model_file::EXTENSION]);
        if let Some(m) = doc.editor.model_file() {
            let path = m.as_path();
            if let Some(dir) = path.parent() {
                dialog = dialog.set_directory(dir);
            }
            if let Some(name) = path.file_name() {
                dialog = dialog.set_file_name(name.to_string_lossy());
            }
        } else {
            if let Some(dir) = doc.editor.path() {
                dialog = dialog.set_directory(dir);
            }
            let name = mint_ac::imported_from(doc.editor.project())
                .map_or_else(|_| doc.name(), |i| i.model.to_owned());
            dialog = dialog.set_file_name(format!("{name}.{}", model_file::EXTENSION));
        }
        // A name without the extension is refused rather than completed,
        // since the dialog only asked about overwriting the name it shows.
        if let Some(path) = dialog.save_file() {
            self.send_to(path);
        }
    }

    /// Writes the model to a model file at `path`, links the project to
    /// it, and takes the model as the file holds it (each triangle on the
    /// deepest node of its corners), as one undo step, for Replace model
    /// and later reads to start from.
    fn send_to(&mut self, path: PathBuf) {
        let Some(doc) = &mut self.doc else { return };
        let sent = ModelFilePath::new(path).and_then(|path| {
            let meshes = model_file::write(
                doc.editor.project(),
                &path,
                &doc.variants,
                mint_ac::MODEL_FILE_UNITS,
            )?;
            Ok((path, meshes))
        });
        let (path, meshes) = match sent {
            Ok(sent) => sent,
            Err(e) => return self.fail(e.to_string()),
        };
        doc.watch.known(watch::stamp(path.as_path()));
        let shown = path.as_path().display().to_string();
        doc.editor.set_model_file(path);
        match doc.editor.edit(|p| p.set_meshes(meshes)) {
            Ok(()) => self.tell(format!(
                "Sent the model to {shown}; import it in Blender with Merge Vertices on and Pack Images off"
            )),
            Err(e) => self.fail(format!("Sent the model to {shown}, but couldn't take it back: {e}")),
        }
    }

    /// Reads the model file's meshes into the project, as one undo step.
    fn reload_model_file(&mut self) {
        let Some(doc) = &mut self.doc else { return };
        let Some(path) = doc.editor.model_file().cloned() else {
            return;
        };
        let shown = path.as_path().display();
        match doc.read_model_file(&path) {
            Ok(false) => self.tell(format!("Read {shown}; the model is unchanged")),
            Ok(true) => self.tell(format!("Read the model from {shown}")),
            Err(e) => self.fail(format!("Couldn't read {shown}: {e}")),
        }
    }

    /// Reads the model file again once another program has changed it,
    /// while nothing else is under way.
    fn follow_model_file(&mut self, ctx: &egui::Context) {
        let Some(doc) = &mut self.doc else { return };
        let Some(path) = doc.editor.model_file() else {
            return;
        };
        ctx.request_repaint_after(watch::POLL);
        // Nothing changes the project under a dialog or a drag.
        let busy = self.dialog.is_some()
            || self.texture_view.dragging()
            || ctx.input(|i| i.pointer.any_down());
        if !busy && doc.watch.poll(watch::stamp(path.as_path()), Instant::now()) {
            self.reload_model_file();
        }
    }

    /// Asks to replace the imported texture set's source in the decomp.
    fn replace_texture_set(&mut self) {
        self.status = None;
        let (Some(doc), Some(decomp)) = (&self.doc, self.decomp()) else {
            return;
        };
        let result = export_texture_set(doc.editor.project()).and_then(|e| {
            decomp
                .check_texture_set(&e)
                .map(|p| (e, p))
                .map_err(|e| e.to_string())
        });
        match result {
            Ok((export, path)) => self.ask(Confirm::ReplaceTextureSet(export, path)),
            Err(e) => self.fail(e),
        }
    }

    /// Asks to replace the imported model's source in the decomp.
    fn replace_model(&mut self) {
        self.status = None;
        let (Some(doc), Some(decomp)) = (&self.doc, self.decomp()) else {
            return;
        };
        let result = export_model(doc.editor.project()).and_then(|e| {
            decomp
                .check_model(&e)
                .map(|p| (e, p))
                .map_err(|e| e.to_string())
        });
        match result {
            Ok((export, path)) => self.ask(Confirm::ReplaceModel(export, path)),
            Err(e) => self.fail(e),
        }
    }

    /// Opens the dialog for the new villager's settings: the project's own,
    /// or for a project that changes a villager the game has, ones to start
    /// from.
    fn edit_villager(&mut self) {
        self.status = None;
        let (Some(doc), Some(decomp)) = (&self.doc, self.decomp()) else {
            return;
        };
        let project = doc.editor.project();
        let form = (|| -> Result<VillagerForm, String> {
            let taken = decomp.mod_slots().map_err(|e| e.to_string())?;
            let options = &project.target().options;
            if options.contains_key(mint_ac::OPTION_MOD) {
                // As the project has them, valid or not, for the dialog to
                // say what's wrong.
                let option = |key: &str| options.get(key).cloned().unwrap_or_default();
                return Ok(VillagerForm {
                    mod_name: option(mint_ac::OPTION_MOD),
                    slot: option(mint_ac::OPTION_SLOT),
                    name: option(mint_ac::OPTION_NAME),
                    catchphrase: option(mint_ac::OPTION_CATCHPHRASE),
                    personality: mint_ac::Personality::parse(&option(mint_ac::OPTION_PERSONALITY))
                        .unwrap_or(mint_ac::Personality::Normal),
                    taken,
                });
            }
            let imported = mint_ac::imported_from(project).map_err(|e| e.to_string())?;
            let base = decomp
                .new_villager_base(imported.texture_set)
                .map_err(|e| e.to_string())?;
            let personality = decomp.personality(&base).map_err(|e| e.to_string())?;
            let free = (0..mint_ac::VillagerSlot::COUNT)
                .find(|&s| !taken.iter().any(|(t, _)| t.get() == s))
                .ok_or("Every villager slot is taken by a mod")?;
            let stem = doc
                .editor
                .path()
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().into_owned());
            Ok(VillagerForm {
                mod_name: mod_name_from(
                    &stem.unwrap_or_else(|| format!("{}_new", imported.texture_set)),
                ),
                slot: free.to_string(),
                name: String::new(),
                catchphrase: String::new(),
                personality,
                taken,
            })
        })();
        match form {
            Ok(form) => self.dialog = Some(Dialog::Villager(form)),
            Err(e) => self.fail(e),
        }
    }

    /// Exports the new villager as a mod, asking first to replace an earlier
    /// export.
    fn export_mod(&mut self) {
        self.status = None;
        let (Some(doc), Some(decomp)) = (&self.doc, self.decomp()) else {
            return;
        };
        let result = decomp
            .export_mod(doc.editor.project())
            .and_then(|e| decomp.check_mod(&e).map(|holds| (e, holds)));
        match result {
            Ok((export, Some(holds))) => {
                let dir = decomp.mod_dir(&export.villager().mod_name);
                self.ask(Confirm::ReplaceMod(export, dir, holds));
            }
            Ok((export, None)) => self.write_mod(&export),
            Err(e) => self.fail(e.to_string()),
        }
    }

    fn write_mod(&mut self, export: &mint_ac::ModExport) {
        let Some(decomp) = self.decomp() else { return };
        match decomp.write_mod(export) {
            Ok(dir) => self.tell(format!(
                "Wrote {}, drawn on model {}; build with `python configure.py --non-matching && ninja`",
                dir.display(),
                export.model()
            )),
            Err(e) => self.fail(e.to_string()),
        }
    }

    /// Whether the open project can export now, or why not; `None` with no
    /// project open.
    fn export_ready(&mut self) -> Option<Ready> {
        // The open decomp, or its files, can change without an edit, and
        // checking costs only a file stat, so this isn't cached with the
        // project's check.
        let builds_mods = self.decomp().map(Decomp::check_builds_mods);
        let doc = self.doc.as_mut()?;
        let Some(builds_mods) = builds_mods else {
            return Some(Ready::Nothing(
                "Open the decomp this project came from".into(),
            ));
        };
        let generation = doc.editor.generation();
        if doc.check.as_ref().is_none_or(|(g, _)| *g != generation) {
            doc.check = Some((generation, Ready::of(doc.editor.project())));
        }
        let ready = doc.check.as_ref().map(|(_, ready)| ready.clone())?;
        Some(match (ready, builds_mods) {
            (Ready::Mod(Ok(())), Err(e)) => Ready::Mod(Err(e.to_string())),
            (ready, _) => ready,
        })
    }

    /// The painted variant shown and what is picked in it, for a control to
    /// edit.
    fn target(&mut self) -> Option<Target<'_>> {
        let doc = self.doc.as_mut()?;
        let variant = doc.variant()?;
        Some(Target::new(
            &mut doc.editor,
            variant,
            &mut doc.selection,
            &mut self.refusal,
        ))
    }

    fn set_tool(&mut self, tool: Tool) {
        if self.tool != tool {
            self.tool = tool;
            self.texture_view.clear_pen();
        }
    }

    /// Whether a stamp can be placed on the picked layer now, or why not.
    fn stamp_ready(&self) -> Result<(), String> {
        let doc = self.doc.as_ref().ok_or("Open a project to place stamps")?;
        let r = doc
            .variant()
            .ok_or("An external texture is filled in by the game, and isn't painted.")?;
        texture_view::drawable(doc.editor.project(), r, &doc.selection)
    }

    /// Picks the Stamp tool to place `stamp`, named `name`. Its colors are
    /// chosen at once if each matches a palette entry exactly; otherwise
    /// [`Self::ask_stamp_colors`] asks.
    fn arm(&mut self, name: String, stamp: Arc<Stamp>) {
        let Some(doc) = &self.doc else { return };
        self.placing = Some(Placing::new(name, stamp, doc.editor.project().palette()));
        self.set_tool(Tool::Stamp);
    }

    /// Asks what the Stamp tool's stamp colors become, if they are still to
    /// be chosen.
    fn ask_stamp_colors(&mut self) {
        if self.tool != Tool::Stamp || self.dialog.is_some() {
            return;
        }
        let (Some(placing), Some(doc)) = (&self.placing, &self.doc) else {
            return;
        };
        if placing.choices.is_none() {
            let choices = stamps::nearest_choices(&placing.stamp, doc.editor.project().palette());
            self.dialog = Some(Dialog::StampColors { choices });
        }
    }

    /// Asks for the name of a new stamp of the picked shapes.
    fn ask_stamp_name(&mut self) {
        let Some(doc) = &self.doc else { return };
        let Some(r) = doc.variant() else { return };
        let project = doc.editor.project();
        let Some(layer) = project.variant(r).layers().get(doc.selection.layer) else {
            return;
        };
        let mut picked = doc.selection.shapes.clone();
        picked.sort_unstable();
        let shapes = picked
            .iter()
            .filter_map(|&s| layer.shapes().get(s).cloned())
            .collect();
        let Some(shapes) = NonEmpty::from_vec(shapes) else {
            return;
        };
        match Stamp::from_shapes(shapes, project.palette()) {
            Ok(stamp) => {
                self.dialog = Some(Dialog::SaveStamp {
                    name: String::new(),
                    stamp,
                });
            }
            Err(e) => self.fail(e.to_string()),
        }
    }

    /// The kind of the picked layer, or `None` with no painted variant
    /// shown or no layers in it. A pick past the top, as after an undo, is
    /// of the top layer, as [`Selection::fit`] makes it.
    fn picked_kind(&self) -> Option<LayerKind> {
        let doc = self.doc.as_ref()?;
        let layers = doc.editor.project().variant(doc.variant()?).layers();
        layers
            .get(doc.selection.layer)
            .or(layers.last())
            .map(Layer::kind)
    }

    /// Whether `tool` can be picked with a layer of `kind` picked: it works
    /// there, and for Stamp, a stamp has been chosen.
    fn can_use(&self, tool: Tool, kind: Option<LayerKind>) -> bool {
        kind.is_none_or(|k| tool.works_on(k)) && (tool != Tool::Stamp || self.placing.is_some())
    }

    /// Switches to a tool that works on the picked layer, if the current one
    /// doesn't.
    fn fit_tool(&mut self) {
        if let Some(kind) = self.picked_kind() {
            self.set_tool(self.tool.on(kind));
        }
    }

    /// Shows a variant in the Texture View, and that variant of its texture
    /// in the Model View. Picks don't carry over to another variant.
    fn show_variant(&mut self, r: VariantRef) {
        let Some(doc) = &mut self.doc else { return };
        let i = r.texture.index();
        if (doc.selected, doc.variants[i]) != (Some(r.texture), r.variant) {
            doc.selected = Some(r.texture);
            doc.variants[i] = r.variant;
            doc.selection = Selection::top(doc.editor.project(), r);
            self.texture_view.clear_pen();
        }
    }

    fn menu_bar(&mut self, ui: &mut egui::Ui) {
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| self.file_menu(ui));
            ui.menu_button("Edit", |ui| self.edit_menu(ui));
            ui.menu_button("View", |ui| self.view_menu(ui));
        });
    }

    fn file_menu(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let has_doc = self.doc.is_some();
        if ui.button("Open project…").clicked()
            && let Some(dir) = rfd::FileDialog::new()
                .set_title("Open project folder")
                .pick_folder()
        {
            self.replace(Replace::Open(dir), &ctx);
        }
        let save = egui::Button::new("Save").shortcut_text(ctx.format_shortcut(&SAVE));
        if ui.add_enabled(has_doc, save).clicked() {
            self.save();
        }
        if ui
            .add_enabled(has_doc, egui::Button::new("Save as…"))
            .clicked()
        {
            self.save_as();
        }
        ui.separator();
        if ui.button("Open decomp…").clicked() {
            self.dialog = Some(Dialog::OpenDecomp {
                path: self.decomp_path.clone(),
                version: self.version.clone(),
            });
        }
        let import = egui::Button::new("Import villager…");
        if ui
            .add_enabled(self.picker.is_some(), import)
            .on_disabled_hover_text("Open a decomp first")
            .clicked()
            && let Some(picker) = &mut self.picker
        {
            picker.open();
        }
        ui.separator();
        self.model_file_items(ui);
        ui.separator();
        let folder = self.library.dir();
        let why = folder.as_ref().err().cloned().unwrap_or_default();
        if ui
            .add_enabled(folder.is_ok(), egui::Button::new("Open stamp folder"))
            .on_hover_text("The folder of the Stamp Library, one file per stamp")
            .on_disabled_hover_text(why)
            .clicked()
        {
            let opened = self.library.create_dir().and_then(|()| {
                let failed = self.opener_failed.0.clone();
                open_folder(ui.ctx(), self.library.dir()?, failed)
            });
            if let Err(e) = opened {
                self.fail(e);
            }
        }
        ui.separator();
        let ready = self
            .export_ready()
            .unwrap_or_else(|| Ready::Nothing("No project is open".into()));
        let textures = ready.texture_set_problem();
        let model_problem = ready.model_problem();
        let imported = self.doc.as_ref().and_then(|d| {
            mint_ac::imported_from(d.editor.project())
                .ok()
                .map(|i| (i.model.to_owned(), i.texture_set.to_owned()))
        });
        let (model, set) = imported.unzip();
        let named = |what: &str, name: Option<String>| {
            name.map_or_else(
                || format!("Replace {what} in the decomp…"),
                |name| format!("Replace {what} {name} in the decomp…"),
            )
        };
        if ui
            .add_enabled(
                textures.is_none(),
                egui::Button::new(named("texture set", set)),
            )
            .on_hover_text("The villager's textures; other villagers on its model keep theirs")
            .on_disabled_hover_text(textures.unwrap_or_default())
            .clicked()
        {
            self.replace_texture_set();
        }
        if ui
            .add_enabled(
                model_problem.is_none(),
                egui::Button::new(named("model", model)),
            )
            .on_hover_text("The geometry of every villager drawn on this model")
            .on_disabled_hover_text(model_problem.unwrap_or_default())
            .clicked()
        {
            self.replace_model();
        }
        ui.separator();
        self.villager_items(ui, &ready);
    }

    /// The File menu's commands for a new villager.
    /// `ready` is the open project's [`Self::export_ready`].
    fn villager_items(&mut self, ui: &mut egui::Ui, ready: &Ready) {
        let new = self
            .doc
            .as_ref()
            .map(|d| mint_ac::NewVillager::of(d.editor.project()));
        let problem = match ready {
            Ready::Nothing(e) | Ready::Mod(Err(e)) => Some(e.clone()),
            _ => None,
        };
        // Saved options, valid or not, make the project a new villager.
        let has_villager = self.doc.as_ref().is_some_and(|d| {
            d.editor
                .project()
                .target()
                .options
                .contains_key(mint_ac::OPTION_MOD)
        });
        let villager = new.and_then(Result::ok).flatten();
        if let Some(v) = &villager
            && ui
                .add_enabled(
                    problem.is_none(),
                    egui::Button::new(format!("Export mod {} to the decomp", v.mod_name)),
                )
                .on_hover_text(format!(
                    "Write the new villager to mods/{} in the decomp, for modded builds",
                    v.mod_name
                ))
                .on_disabled_hover_text(problem.clone().unwrap_or_default())
                .clicked()
        {
            self.export_mod();
        }
        let text = if has_villager {
            "Edit new villager…"
        } else {
            "Make a new villager…"
        };
        if ui
            .add_enabled(
                self.doc.is_some() && self.picker.is_some(),
                egui::Button::new(text),
            )
            .on_hover_text(
                "A villager the game doesn't have, based on this one, which exports as a mod",
            )
            .on_disabled_hover_text(problem.unwrap_or_default())
            .clicked()
        {
            self.edit_villager();
        }
    }

    /// The File menu's commands for the model file.
    fn model_file_items(&mut self, ui: &mut egui::Ui) {
        let has_doc = self.doc.is_some();
        let linked = self
            .doc
            .as_ref()
            .and_then(|d| d.editor.model_file())
            .cloned();
        if ui
            .add_enabled(has_doc, egui::Button::new("Send to model file…"))
            .on_hover_text(
                "Write the model as glTF binary (.glb) for editing in Blender; \
                 the project reads it again whenever it changes",
            )
            .clicked()
        {
            self.send_to_model_file();
        }
        let path = linked.as_ref().map(ModelFilePath::as_path);
        let item = |ui: &mut egui::Ui, text: &str| {
            ui.add_enabled(path.is_some(), egui::Button::new(text))
                .on_disabled_hover_text(NO_MODEL_FILE)
                .clicked()
        };
        if item(ui, "Reload model file") {
            self.reload_model_file();
        }
        if item(ui, "Copy model file path")
            && let Some(path) = path
        {
            ui.ctx().copy_text(path.display().to_string());
            self.tell(format!("Copied {}", path.display()));
        }
        if item(ui, "Open model file folder")
            && let Some(dir) = path.and_then(Path::parent)
            && let Err(e) = open_folder(ui.ctx(), dir, self.opener_failed.0.clone())
        {
            self.fail(e);
        }
    }

    fn edit_menu(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let item = |text: &str, shortcut: &KeyboardShortcut| {
            egui::Button::new(text.to_owned()).shortcut_text(ctx.format_shortcut(shortcut))
        };
        let (undo, redo) = self.doc.as_ref().map_or((false, false), |d| {
            (d.editor.can_undo(), d.editor.can_redo())
        });
        if ui.add_enabled(undo, item("Undo", &UNDO)).clicked()
            && let Some(d) = &mut self.doc
        {
            d.undo();
        }
        if ui.add_enabled(redo, item("Redo", &REDO)).clicked()
            && let Some(d) = &mut self.doc
        {
            d.redo();
        }
        ui.separator();
        let (shapes, anchor) = self.target().map_or((false, false), |t| {
            let picked = t.selection();
            (!picked.shapes.is_empty(), picked.anchor.is_some())
        });
        if ui
            .add_enabled(shapes, item("Duplicate shapes", &DUPLICATE))
            .clicked()
            && let Some(mut t) = self.target()
        {
            panels::duplicate(&mut t);
        }
        if ui
            .add_enabled(shapes, egui::Button::new("Save as stamp…"))
            .clicked()
        {
            self.ask_stamp_name();
        }
        let delete = if anchor {
            "Delete anchor"
        } else {
            "Delete shapes"
        };
        if ui.add_enabled(shapes, egui::Button::new(delete)).clicked()
            && let Some(mut t) = self.target()
        {
            panels::delete(&mut t);
        }
    }

    fn view_menu(&mut self, ui: &mut egui::Ui) {
        ui.checkbox(
            &mut self.view.linear_filter,
            "Smooth filtering (as in game)",
        );
        ui.checkbox(&mut self.view.show_uv, "UV layout in the Texture View");
        ui.checkbox(
            &mut self.view.ghost_cursor,
            "Ghost Cursor in the other view",
        );
        ui.separator();
        if ui.button("Fit texture to view").clicked() {
            self.texture_view.fit();
        }
        ui.separator();
        ui.weak("Texture View: scroll to zoom, middle-drag to pan,");
        ui.weak("middle double-click to fit.");
        ui.weak("Model View: in Orbit mode, drag to turn and pick an");
        ui.weak("animation to play; in Paint mode, draw with the tools and");
        ui.weak("middle-drag to turn. Scroll to zoom.");
    }

    /// The last thing done or what went wrong, and at the right whether the
    /// project can export.
    fn status_bar(&mut self, ui: &mut egui::Ui) {
        // A refusal lasts until the project changes, as when the user fixes
        // what caused it.
        if let Some(Status::Refused { generation, .. }) = self.status
            && self
                .doc
                .as_ref()
                .is_none_or(|d| d.editor.generation() != generation)
        {
            self.status = None;
        }
        let ready = self.export_ready();
        ui.horizontal(|ui| {
            let half = ui.available_width() * 0.5;
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let problem = match &ready {
                    None => None,
                    Some(Ready::All) => {
                        ui.label("Ready to export");
                        None
                    }
                    Some(Ready::Mod(Ok(()))) => {
                        ui.label("Ready to export the mod");
                        None
                    }
                    Some(Ready::Mod(Err(e))) => Some(format!("Can't export the mod: {e}")),
                    Some(Ready::TextureSet(e)) => Some(format!("Can't export the model: {e}")),
                    Some(Ready::Nothing(e)) => Some(format!("Can't export: {e}")),
                };
                if let Some(problem) = problem {
                    let text = egui::RichText::new(problem).color(WARNING);
                    ui.scope(|ui| {
                        ui.set_max_width(half);
                        // Hovering a cut-off label shows all of it.
                        ui.add(egui::Label::new(text).truncate());
                    });
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    let text = match &self.status {
                        Some(Status::Error(e) | Status::Refused { message: e, .. }) => {
                            egui::RichText::new(e).color(ERROR)
                        }
                        Some(Status::Info(m)) => egui::RichText::new(m),
                        None => egui::RichText::new(" "),
                    };
                    ui.add(egui::Label::new(text).truncate());
                });
            });
        });
    }

    /// The palette, the layers of the variant shown, and under them the
    /// Stamp Library.
    fn dock(&mut self, ui: &mut egui::Ui) {
        egui::Panel::bottom("stamps")
            .resizable(false)
            .frame(egui::Frame::NONE)
            .show(ui, |ui| self.stamp_library(ui));
        let Some(doc) = &mut self.doc else { return };
        panels::palette(ui, &mut doc.editor, &mut self.paint, &mut self.refusal);
        ui.separator();
        ui.strong("Layers");
        let Some(variant) = doc.variant() else {
            ui.weak("An external texture has no layers.");
            return;
        };
        let mut target = Target::new(
            &mut doc.editor,
            variant,
            &mut doc.selection,
            &mut self.refusal,
        );
        // The picked layer's modifiers keep to the bottom, the layer actions
        // over them, and the list scrolls in the rest.
        egui::Panel::bottom("modifiers")
            .resizable(false)
            .frame(egui::Frame::NONE)
            .show(ui, |ui| panels::modifier_stack(ui, &mut target));
        ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
            let action = panels::layer_actions(ui, &target);
            panels::layer_opacity(ui, &mut target);
            ui.separator();
            let menu = ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        panels::layer_list(ui, &mut target, &mut doc.previews, &mut doc.rename)
                    })
                    .inner
            });
            if let Some(action) = action.or(menu.inner) {
                panels::apply_layer_action(&mut target, &mut doc.rename, action);
            }
        });
    }

    /// The stamps in the library, which a click picks to place and a
    /// right-click renames or deletes. Opening the section reads the folder
    /// again.
    fn stamp_library(&mut self, ui: &mut egui::Ui) {
        enum Action {
            Place(String, Arc<Stamp>),
            Rename(String),
            Delete(String),
        }
        ui.separator();
        let ready = self.stamp_ready();
        let armed = self
            .placing
            .as_ref()
            .filter(|_| self.tool == Tool::Stamp)
            .map(|p| (p.name.clone(), p.stamp.clone()));
        let problem = self.library.problem();
        let mut action = None;
        let header = egui::CollapsingHeader::new(egui::RichText::new("Stamps").strong())
            .id_salt("stamps")
            .default_open(true)
            .show(ui, |ui| {
                if let Some(why) = problem {
                    ui.weak(why);
                    return;
                }
                let entries = self.library.entries_mut();
                if entries.is_empty() {
                    ui.weak("No stamps yet. Pick shapes, then use Save as stamp.");
                    return;
                }
                egui::ScrollArea::vertical()
                    .id_salt("stamps")
                    .max_height(STAMPS_HEIGHT)
                    .show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            for entry in entries {
                                ui.vertical(|ui| {
                                    ui.set_width(STAMP_THUMBNAIL.x);
                                    let name = entry.name.clone();
                                    let response = match entry.stamp.clone() {
                                        Ok(stamp) => {
                                            // The one placing, unless its file
                                            // has changed since.
                                            let picked = armed
                                                .as_ref()
                                                .is_some_and(|(n, s)| *n == name && *s == stamp);
                                            let r = thumbnail(ui, STAMP_THUMBNAIL, picked, |ctx| {
                                                // As many pixels as it shows, so
                                                // nothing drawn is dropped.
                                                let side = STAMP_THUMBNAIL.min_elem()
                                                    * ctx.pixels_per_point();
                                                entry.thumbnail(ctx, &stamp, side as u32)
                                            });
                                            let hover = match &ready {
                                                Ok(()) => format!("{name}\nClick to place it"),
                                                Err(why) => format!("{name}\n{why}"),
                                            };
                                            let r = r.on_hover_text(hover);
                                            if r.clicked() && ready.is_ok() {
                                                action = Some(Action::Place(name.clone(), stamp));
                                            }
                                            r
                                        }
                                        Err(e) => {
                                            let (rect, r) = ui.allocate_exact_size(
                                                STAMP_THUMBNAIL,
                                                Sense::click(),
                                            );
                                            let painter = ui.painter();
                                            painter.rect_filled(
                                                rect,
                                                2.0,
                                                ui.visuals().extreme_bg_color,
                                            );
                                            painter.text(
                                                rect.center(),
                                                egui::Align2::CENTER_CENTER,
                                                Icon::TriangleAlert.unicode(),
                                                icons::font(icons::LARGE),
                                                WARNING,
                                            );
                                            r.on_hover_text(format!("{name} can't be read: {e}"))
                                        }
                                    };
                                    response.context_menu(|ui| {
                                        if ui.button("Rename…").clicked() {
                                            action = Some(Action::Rename(name.clone()));
                                        }
                                        if ui.button("Delete…").clicked() {
                                            action = Some(Action::Delete(name.clone()));
                                        }
                                    });
                                    ui.add(
                                        egui::Label::new(egui::RichText::new(&name).small())
                                            .truncate(),
                                    );
                                });
                            }
                        });
                    });
            });
        // The header keeps its state under its own id.
        let id = header.header_response.id;
        let open =
            egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, true)
                .is_open();
        if header.header_response.clicked() && open {
            self.library.scan();
            ui.ctx().request_repaint();
        }
        match action {
            Some(Action::Place(name, stamp)) => self.arm(name, stamp),
            Some(Action::Rename(from)) => {
                self.dialog = Some(Dialog::RenameStamp {
                    name: from.clone(),
                    from,
                });
            }
            Some(Action::Delete(name)) => self.ask(Confirm::DeleteStamp(name)),
            None => {}
        }
    }

    /// A thumbnail of each texture, and under them one of each variant of
    /// the texture shown.
    fn texture_strip(&mut self, ui: &mut egui::Ui) {
        let Some(doc) = &mut self.doc else { return };
        let mut show = None;
        let generation = doc.editor.generation();
        let project = doc.editor.project();
        ui.horizontal_wrapped(|ui| {
            for (i, t) in project.textures().iter().enumerate() {
                let r = VariantRef {
                    texture: TextureId(i as u32),
                    variant: doc.variants[i],
                };
                let picked = doc.selected == Some(r.texture);
                let image = |ctx: &egui::Context| doc.previews.variant(ctx, project, generation, r);
                if thumbnail(ui, THUMBNAIL, picked, image)
                    .on_hover_text(texture_label(t))
                    .clicked()
                {
                    show = Some(r);
                }
            }
            if let Some(texture) = doc.selected {
                caption(ui, texture_label(project.texture(texture)));
            }
        });
        let Some(texture) = doc.selected else { return };
        let variants = project.texture(texture).variants();
        if variants.len() > 1 {
            let shown = doc.variants[texture.index()];
            ui.horizontal_wrapped(|ui| {
                for (variant, v) in variants.iter().enumerate() {
                    let r = VariantRef { texture, variant };
                    let image =
                        |ctx: &egui::Context| doc.previews.variant(ctx, project, generation, r);
                    if thumbnail(ui, THUMBNAIL, shown == variant, image)
                        .on_hover_text(format!("Variant {}", v.name))
                        .clicked()
                    {
                        show = Some(r);
                    }
                }
                caption(ui, format!("variant {}", variants[shown].name));
            });
        }
        if let Some(r) = show {
            self.show_variant(r);
        }
    }

    /// The style bar, one row high whatever it holds, so the Texture View
    /// under it stays put when shapes are picked. What doesn't fit scrolls
    /// with the wheel, without a scroll bar, which would cover the controls.
    fn style_bar(&mut self, ui: &mut egui::Ui) {
        let Some(doc) = &mut self.doc else { return };
        let (mut save, mut recolor) = (false, false);
        ui.style_mut().always_scroll_the_only_direction = true;
        egui::ScrollArea::horizontal()
            .id_salt("style bar")
            .auto_shrink([false, true])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let Some(variant) = doc.variant() else {
                        ui.weak("An external texture is filled in by the game, and isn't painted.");
                        return;
                    };
                    if self.tool == Tool::Stamp
                        && let Some(placing) = &self.placing
                    {
                        panels::bar_label(ui, "Stamp", "The stamp a click places");
                        ui.strong(&placing.name);
                        recolor = ui
                            .button("Colors…")
                            .on_hover_text("Choose the palette entry each stamp color becomes")
                            .clicked();
                        ui.separator();
                    }
                    let mut target = Target::new(
                        &mut doc.editor,
                        variant,
                        &mut doc.selection,
                        &mut self.refusal,
                    );
                    save = panels::style_bar(ui, &mut target, &mut self.paint, self.tool);
                });
            });
        if save {
            self.ask_stamp_name();
        }
        if recolor && let (Some(placing), Some(doc)) = (&mut self.placing, &self.doc) {
            let palette = doc.editor.project().palette();
            let choices = placing
                .current(palette)
                .unwrap_or_else(|| stamps::nearest_choices(&placing.stamp, palette));
            self.dialog = Some(Dialog::StampColors { choices });
        }
    }

    /// The tools, those that don't work on the picked layer disabled.
    fn tool_strip(&mut self, ui: &mut egui::Ui) {
        let kind = self.picked_kind();
        for tool in Tool::ALL {
            let icon = icons::text(tool_icon(tool), icons::LARGE);
            let button =
                egui::Button::selectable(self.tool == tool, icon).min_size(egui::vec2(28.0, 28.0));
            let keys = ui.ctx().format_shortcut(&tool.shortcut());
            let hover = format!("{} ({keys})", tool.label());
            let works = self.can_use(tool, kind);
            let disabled = match kind {
                _ if tool == Tool::Stamp => {
                    format!("{hover}\nChoose a stamp under Stamps to use it")
                }
                Some(LayerKind::Vector) => format!("{hover}\nPick a raster layer to use it"),
                _ => format!("{hover}\nPick a vector layer to use it"),
            };
            if ui
                .add_enabled(works, button)
                .on_hover_text(hover)
                .on_disabled_hover_text(disabled)
                .clicked()
            {
                self.set_tool(tool);
            }
        }
    }

    /// The Texture View under its texture strip and style bar, with the
    /// tools at its left. `idle` is whether the controls take input.
    fn texture_pane(&mut self, ui: &mut egui::Ui, idle: bool) {
        ui.add_enabled_ui(idle, |ui| {
            self.texture_strip(ui);
            // After the dock and the texture strip, where the picked layer
            // may have changed, and before the style bar, which shows the
            // tool's settings.
            self.fit_tool();
            self.style_bar(ui);
        });
        ui.separator();
        let painted = self.doc.as_ref().is_some_and(|d| d.variant().is_some());
        let rest = ui.available_rect_before_wrap();
        let (tools, view) = rest.split_left_right_at_x(rest.left() + TOOLS_WIDTH);
        ui.scope_builder(egui::UiBuilder::new().max_rect(tools), |ui| {
            ui.add_enabled_ui(idle && painted, |ui| self.tool_strip(ui));
        });
        ui.scope_builder(egui::UiBuilder::new().max_rect(view), |ui| {
            self.texture_view(ui);
        });
    }

    /// The Model View, with its mode selector. In Paint mode, the tools
    /// draw on the texture under the pointer, which a press shows in the
    /// Texture View. `idle` is whether the selector takes input.
    fn model_view(&mut self, ui: &mut egui::Ui, idle: bool) {
        // The mode selector has a strip of its own, so a press on it never
        // reaches the model.
        let full = ui.available_rect_before_wrap();
        let (bar, rect) = full.split_top_bottom_at_y(full.top() + MODE_BAR_HEIGHT);
        ui.scope_builder(egui::UiBuilder::new().max_rect(bar), |ui| {
            ui.add_enabled_ui(idle, |ui| self.mode_selector(ui));
        });
        // Clicks and drags without keyboard focus, as in the Texture View, so
        // Enter isn't a click here.
        let response = ui.allocate_rect(rect, Sense::CLICK | Sense::DRAG);
        self.model.hovered = response.hovered();
        self.model_ghost = None;
        let dragging = self.texture_view.dragging();
        let Some(doc) = &mut self.doc else {
            return;
        };
        doc.refresh_scene(&mut self.generation, self.view.linear_filter, dragging);
        let paint = self.model.mode.is_paint() && self.dialog.is_none();
        // The middle button turns the camera in either mode.
        let orbit = response.dragged_by(egui::PointerButton::Middle)
            || (!paint && response.dragged_by(egui::PointerButton::Primary));
        // The camera holds still while a drag paints, so the drag's path stays
        // on the surface it was traced on.
        let camera = &mut self.model.camera;
        if orbit && !dragging {
            let d = response.drag_delta();
            camera.yaw -= d.x * 0.01;
            camera.pitch = (camera.pitch + d.y * 0.01).clamp(-1.5, 1.5);
        }
        if response.hovered() && !dragging {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            camera.distance *= (-scroll * 0.002).exp();
        }
        let pointer = response
            .interact_pointer_pos()
            .or_else(|| response.hover_pos());
        let hit = pointer
            .filter(|_| paint)
            .and_then(|p| self.model.hit(&doc.surface, rect, p));
        if paint {
            self.paint_model(ui, &response, rect, pointer, hit);
        }
        let dragging = self.texture_view.dragging();
        let Some(doc) = &mut self.doc else {
            return;
        };
        doc.refresh_scene(&mut self.generation, self.view.linear_filter, dragging);

        // The tool's footprint where the pointer meets a painted texture in
        // Paint mode, or else the Texture View's Ghost Cursor.
        let project = doc.editor.project();
        let own = hit
            .filter(|h| response.hovered() && !project.texture(h.texture).variants().is_empty())
            .map(|h| (h.texture, h.point));
        if self.view.ghost_cursor {
            self.model_ghost = own;
        }
        let ghost = own
            .or(self.texture_ghost.filter(|_| self.view.ghost_cursor))
            .and_then(|(texture, at)| {
                ghost(self.tool, self.paint, self.placing.as_ref(), texture, at)
            });
        let animated = self.model.mode.playback().map(|p| {
            let frame = &p.animation.frames()[p.frame()];
            Arc::new(scene::animated_vertices(project, frame))
        });
        let aspect = rect.width() / rect.height().max(1.0);
        ui.painter().add(egui_wgpu::Callback::new_paint_callback(
            rect,
            ModelCallback {
                scene: doc.scene.clone(),
                animated,
                view_proj: self.model.camera.view_proj(aspect),
                linear_filter: self.view.linear_filter,
                ghost,
            },
        ));
    }

    /// The Model View's mode buttons, and the animation it plays in Orbit
    /// mode.
    fn mode_selector(&mut self, ui: &mut egui::Ui) {
        // Playing moves the model on with time, not with input.
        if let Mode::Orbit(Some(p)) = &mut self.model.mode
            && p.advance(f64::from(ui.input(|i| i.stable_dt)))
        {
            ui.ctx().request_repaint();
        }
        ui.horizontal_centered(|ui| {
            let paint = self.model.mode.is_paint();
            let orbit =
                egui::Button::selectable(!paint, (icons::text(Icon::Orbit, icons::SMALL), "Orbit"));
            let hover = "Drag to turn the camera around the model.";
            if ui.add(orbit).on_hover_text(hover).clicked() && paint {
                self.model.mode = Mode::default();
            }
            let button = egui::Button::selectable(
                paint,
                (icons::text(Icon::Paintbrush, icons::SMALL), "Paint"),
            );
            let hover = "Draw on the model with the picked tool.\nMiddle-drag to turn the camera.";
            if ui.add(button).on_hover_text(hover).clicked() {
                // The model holds still for painting.
                self.model.mode = Mode::Paint;
            }
            ui.separator();
            self.animation_controls(ui);
        });
    }

    /// The animation picker and, with one playing, play/pause and the frame
    /// shown.
    fn animation_controls(&mut self, ui: &mut egui::Ui) {
        // Animations play on the open project, from its decomp.
        let decomp = self.doc.as_ref().and(self.picker.as_ref()).map(Picker::decomp);
        let shown = self
            .model
            .mode
            .playback()
            .map(|p| p.animation.name.as_str());
        match self.animations.show(ui, decomp, shown) {
            // Paint already shows the pose.
            Some(Pick::Pose) if self.model.mode.playback().is_some() => {
                self.model.mode = Mode::default();
            }
            // Playing shows the Orbit mode's model, which moves.
            Some(Pick::Animation(Ok(a))) => self.model.mode = Mode::Orbit(Some(Playback::new(a))),
            Some(Pick::Animation(Err(e))) => self.fail(e),
            Some(Pick::Pose) | None => {}
        }
        let Mode::Orbit(Some(p)) = &mut self.model.mode else {
            return;
        };
        let (icon, hover) = if p.playing {
            (Icon::Pause, "Pause")
        } else {
            (Icon::Play, "Play")
        };
        if ui
            .button(icons::text(icon, icons::SMALL))
            .on_hover_text(hover)
            .clicked()
        {
            p.playing = !p.playing;
        }
        let frames = p.animation.frames().len();
        let mut frame = p.frame() + 1;
        // The slider takes the rest of the bar.
        ui.spacing_mut().slider_width = (ui.available_width() - 80.0).max(40.0);
        let slider = egui::Slider::new(&mut frame, 1..=frames)
            .custom_formatter(|f, _| format!("{f:.0} of {frames}"))
            .custom_parser(|s| s.split_whitespace().next()?.parse().ok());
        let response = ui
            .add(slider)
            .on_hover_text("The frame shown. Drag to pick one.");
        if response.changed() {
            // Picking a frame holds it.
            p.playing = false;
            p.seek(frame - 1);
        }
    }

    /// Paint-mode input over the Model View, whose pointer is at `pointer`
    /// and meets the model at `hit`.
    fn paint_model(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        rect: egui::Rect,
        pointer: Option<egui::Pos2>,
        hit: Option<crate::surface::Hit>,
    ) {
        // Where the primary button went down and came up this frame, which
        // may differ from where the pointer is by the time the frame sees
        // them.
        let button = |pressed| {
            ui.input(|i| {
                i.events.iter().find_map(|e| match e {
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: p,
                        ..
                    } if *p == pressed => Some(*pos),
                    _ => None,
                })
            })
        };
        let (pressed_at, release) = (button(true), button(false));
        let origin = pressed_at
            .or_else(|| ui.input(|i| i.pointer.press_origin()))
            .or(pointer);
        // A drag finishes on the texture it began on, even if a new press
        // arrives before its release is seen.
        if response.hovered()
            && ui.input(|i| i.pointer.primary_pressed())
            && !self.texture_view.dragging()
            && let Some(doc) = &self.doc
            && let Some(h) = origin.and_then(|o| self.model.hit(&doc.surface, rect, o))
        {
            self.paint_texture(h.texture);
            // The tools fit the texture now shown before the press acts.
            self.fit_tool();
        }
        let Some(doc) = &mut self.doc else { return };
        let Some(r) = doc.variant() else { return };
        let on = |h: Option<crate::surface::Hit>| h.filter(|h| h.texture == r.texture);
        let mut press = None;
        if response.drag_started_by(egui::PointerButton::Primary)
            && let Some(origin) = origin
        {
            press = on(self.model.press(&doc.surface, rect, origin)).map(|h| h.point);
        }
        // A drag's path, for the tools that follow it, up to where the
        // pointer is, or on the release's frame to where the button let go.
        let primary = egui::PointerButton::Primary;
        let end = if response.drag_stopped_by(primary) {
            release.or(pointer)
        } else {
            pointer.filter(|_| response.dragged_by(primary))
        };
        let path = match end {
            Some(p) if !matches!(self.tool, Tool::Select | Tool::Fill | Tool::Stamp) => {
                self.model.trail(&doc.surface, rect, p, r.texture)
            }
            _ => Vec::new(),
        };
        // A click lands where the button came up, a drag starts where it
        // went down, and either finds what it's near within a reach measured
        // there.
        let acted_at = if response.clicked() {
            release.or(pointer)
        } else if response.drag_started() {
            origin
        } else {
            None
        };
        let acted = acted_at.and_then(|p| Some((p, self.model.hit(&doc.surface, rect, p)?)));
        let texels_per_point = match acted {
            Some((p, h)) if on(Some(h)).is_some() => {
                self.model.texels_per_point(&doc.surface, rect, p, &h)
            }
            _ => 1.0,
        };
        let here = if response.clicked() {
            acted.map(|(_, h)| h)
        } else {
            hit
        };
        let model_pointer = ModelPointer {
            press,
            here: on(here).map(|h| h.point),
            path,
            texels_per_point,
        };
        let canvas = Canvas {
            editor: &mut doc.editor,
            selection: &mut doc.selection,
            paint: self.paint,
            message: &mut self.refusal,
            stamp: self.placing.as_mut(),
        };
        self.texture_view
            .model_interact(ui, response, canvas, r, self.tool, &model_pointer);
    }

    /// Shows `texture`, pressed on in the Model View, in the Texture View so
    /// the tools act on it; refuses an external texture, and another
    /// texture while a pen path is open on this one.
    fn paint_texture(&mut self, texture: TextureId) {
        let Some(doc) = &self.doc else { return };
        let t = doc.editor.project().texture(texture);
        if t.variants().is_empty() {
            self.refusal = Some(format!(
                "{} is filled in by the game, and isn't painted.",
                t.name
            ));
            return;
        }
        if doc.selected == Some(texture) {
            return;
        }
        if self.texture_view.drawing_path() {
            self.refusal = Some(
                "Finish the pen's path, or press Escape to drop it, to draw on another texture."
                    .into(),
            );
            return;
        }
        let variant = doc.variants[texture.index()];
        self.show_variant(VariantRef { texture, variant });
    }

    fn texture_view(&mut self, ui: &mut egui::Ui) {
        let Some(doc) = &mut self.doc else { return };
        let Some(t) = doc.selected else {
            self.texture_ghost = None;
            return;
        };
        self.texture_view.show(
            ui,
            Frame {
                editor: &mut doc.editor,
                previews: &mut doc.previews,
                texture: t,
                variant: doc.variants[t.index()],
                tool: self.tool,
                paint: self.paint,
                selection: &mut doc.selection,
                show_uv: self.view.show_uv,
                input: self.dialog.is_none(),
                message: &mut self.refusal,
                ghost: self
                    .model_ghost
                    .and_then(|(texture, p)| (texture == t).then_some(p)),
                model_hovered: self.model.hovered,
                stamp: self.placing.as_mut(),
            },
        );
        // The Model View, already drawn this frame, shows the Texture View's
        // Ghost Cursor in the next.
        let ghost = self.texture_view.hover().map(|p| (t, p));
        if ghost != self.texture_ghost {
            ui.ctx().request_repaint();
        }
        self.texture_ghost = ghost;
    }

    /// Keyboard shortcuts that work anywhere outside text fields.
    fn shortcuts(&mut self, ctx: &egui::Context) {
        let pressed = |s: &KeyboardShortcut| ctx.input_mut(|i| i.consume_shortcut(s));
        // Text fields keep their own undo, and nothing changes the project
        // under an open dialog.
        // Nor mid-drag, which would keep editing behind them.
        if ctx.text_edit_focused() || self.dialog.is_some() || ctx.input(|i| i.pointer.any_down()) {
            return;
        }
        let (redo, undo) = (pressed(&REDO) || pressed(&REDO_Y), pressed(&UNDO));
        if let Some(d) = &mut self.doc
            && (redo || undo)
        {
            if redo {
                d.redo();
            } else {
                d.undo();
            }
            // An open menu, such as a layer's, would otherwise stay open on
            // whatever now holds its place.
            egui::Popup::close_all(ctx);
        }
        if pressed(&SAVE) && self.doc.is_some() {
            self.save();
        }
        if pressed(&DUPLICATE)
            && let Some(mut t) = self.target()
        {
            panels::duplicate(&mut t);
        }
        let kind = self.picked_kind();
        for tool in Tool::ALL {
            // The modifiers held with the key press itself, which a quick
            // Shift+E can release before the frame's end.
            let keys = tool.shortcut();
            let pressed = ctx.input(|i| {
                i.events.iter().any(|e| {
                    matches!(e, egui::Event::Key { key, pressed: true, modifiers, .. }
                        if *key == keys.logical_key && modifiers.matches_exact(keys.modifiers))
                })
            });
            if pressed && self.can_use(tool, kind) {
                self.set_tool(tool);
            }
        }
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        match self.dialog.take() {
            Some(Dialog::Confirm(confirm)) => self.confirm_dialog(ctx, confirm),
            Some(Dialog::OpenDecomp { path, version }) => self.decomp_dialog(ctx, path, version),
            Some(Dialog::Villager(form)) => self.villager_dialog(ctx, form),
            Some(Dialog::SaveStamp { name, stamp }) => self.save_stamp_dialog(ctx, name, stamp),
            Some(Dialog::RenameStamp { from, name }) => self.rename_stamp_dialog(ctx, from, name),
            Some(Dialog::StampColors { choices }) => self.stamp_colors_dialog(ctx, choices),
            None => {}
        }
    }

    fn confirm_dialog(&mut self, ctx: &egui::Context, confirm: Confirm) {
        let (title, body, action) = match &confirm {
            Confirm::Discard(_) => (
                "Discard changes?",
                "The open project has unsaved changes.".to_owned(),
                "Discard",
            ),
            Confirm::ReplaceTextureSet(_, path) => (
                "Replace texture set?",
                format!(
                    "This overwrites {}. Build the decomp with `python configure.py --non-matching && ninja` to see it.",
                    path.display()
                ),
                "Replace",
            ),
            Confirm::ReplaceModel(export, path) => (
                "Replace model?",
                format!(
                    "This overwrites {}, changing the geometry of every villager drawn on {}. Build the decomp with `python configure.py --non-matching && ninja` to see it.",
                    path.display(),
                    export.model()
                ),
                "Replace",
            ),
            Confirm::SaveOver(dir) => (
                "Replace project?",
                format!(
                    "{} already holds a project, which this replaces.",
                    dir.display()
                ),
                "Replace",
            ),
            Confirm::ReplaceMod(_, dir, holds) => (
                "Replace mod?",
                format!("{} holds {holds}, which this replaces.", dir.display()),
                "Replace",
            ),
            Confirm::DeleteStamp(name) => (
                "Delete stamp?",
                format!(
                    "This removes {name} from the Stamp Library for good. Shapes placed from it stay."
                ),
                "Delete",
            ),
        };
        let choice = modal(ctx, title, action, true, |ui| {
            ui.label(body);
            false
        });
        match (choice, confirm) {
            (None, confirm) => self.dialog = Some(Dialog::Confirm(confirm)),
            (Some(false), _) => {}
            (Some(true), Confirm::Discard(r)) => self.do_replace(r, ctx),
            (Some(true), Confirm::ReplaceTextureSet(export, _)) => {
                let result = self.decomp().map(|d| d.write_texture_set(&export));
                self.wrote_to_decomp(result);
            }
            (Some(true), Confirm::ReplaceModel(export, _)) => {
                let result = self.decomp().map(|d| d.write_model(&export));
                self.wrote_to_decomp(result);
            }
            (Some(true), Confirm::SaveOver(dir)) => self.save_to(dir),
            (Some(true), Confirm::ReplaceMod(export, ..)) => self.write_mod(&export),
            (Some(true), Confirm::DeleteStamp(name)) => match self.library.delete(&name) {
                Ok(()) => {
                    if self.placing.as_ref().is_some_and(|p| p.name == name) {
                        self.placing = None;
                        if self.tool == Tool::Stamp {
                            self.set_tool(Tool::Select);
                        }
                    }
                    self.tell(format!("Deleted stamp {name}"));
                }
                Err(e) => self.fail(e),
            },
        }
    }

    /// Reports a write into the decomp, with no decomp open as `None`, and
    /// refreshes the import list to show it.
    fn wrote_to_decomp(&mut self, result: Option<Result<PathBuf, mint_ac::WriteError>>) {
        match result {
            Some(Ok(path)) => match self.picker.as_mut().map_or(Ok(()), Picker::reload) {
                Ok(()) => self.tell(format!(
                    "Wrote {}; build with `python configure.py --non-matching && ninja`",
                    path.display()
                )),
                Err(e) => self.fail(format!(
                    "Wrote {}, but the import list couldn't be refreshed: {e}",
                    path.display()
                )),
            },
            Some(Err(e)) => self.fail(e.to_string()),
            None => {}
        }
    }

    /// Why `name` can't name a new stamp, if it can't.
    fn stamp_name_problem(&self, name: &str) -> Option<String> {
        match stamps::check_name(name) {
            Err(why) => Some(why),
            Ok(name) if self.library.taken(name) => {
                Some(format!("A stamp named {name:?} already exists"))
            }
            Ok(_) => None,
        }
    }

    /// A field for a stamp's name, which says what's wrong with it. Returns
    /// whether Enter was pressed in it.
    fn stamp_name_field(ui: &mut egui::Ui, name: &mut String, problem: Option<&str>) -> bool {
        let enter = ui
            .horizontal(|ui| {
                ui.label("Name");
                let field = ui.add(egui::TextEdit::singleline(name).desired_width(200.0));
                focus_if_none(ui, &field);
                entered(ui, &field)
            })
            .inner;
        // Nothing to complain about until something is typed.
        match problem {
            Some(why) if !name.is_empty() => {
                ui.colored_label(WARNING, why);
            }
            _ => {
                ui.label(" ");
            }
        }
        enter
    }

    fn save_stamp_dialog(&mut self, ctx: &egui::Context, mut name: String, stamp: Stamp) {
        let problem = self.stamp_name_problem(&name);
        let choice = modal(ctx, "Save as stamp", "Save", problem.is_none(), |ui| {
            ui.label("The picked shapes, saved with their colors to the Stamp Library.");
            Self::stamp_name_field(ui, &mut name, problem.as_deref())
        });
        match choice {
            Some(true) => match self.library.save(&name, &stamp) {
                Ok(()) => self.tell(format!("Saved stamp {}", name.trim())),
                Err(e) => self.fail(e),
            },
            Some(false) => {}
            None => self.dialog = Some(Dialog::SaveStamp { name, stamp }),
        }
    }

    fn rename_stamp_dialog(&mut self, ctx: &egui::Context, from: String, mut name: String) {
        // The name it has needs no complaint, but renames nothing.
        let unchanged = name.trim() == from;
        let problem = (!unchanged)
            .then(|| self.stamp_name_problem(&name))
            .flatten();
        let enabled = !unchanged && problem.is_none();
        let choice = modal(ctx, "Rename stamp", "Rename", enabled, |ui| {
            ui.label(format!("A new name for {from}."));
            Self::stamp_name_field(ui, &mut name, problem.as_deref())
        });
        match choice {
            Some(true) => match self.library.rename(&from, &name) {
                Ok(()) => {
                    let name = name.trim();
                    if let Some(p) = self.placing.as_mut().filter(|p| p.name == from) {
                        name.clone_into(&mut p.name);
                    }
                    self.tell(format!("Renamed stamp {from} to {name}"));
                }
                Err(e) => self.fail(e),
            },
            Some(false) => {}
            None => self.dialog = Some(Dialog::RenameStamp { from, name }),
        }
    }

    /// Chooses what each color of the Stamp tool's stamp becomes: a palette
    /// entry, or a new one. Cancelling before any are chosen leaves the
    /// Stamp tool.
    fn stamp_colors_dialog(&mut self, ctx: &egui::Context, mut choices: Vec<Choice>) {
        let (Some(placing), Some(doc)) = (&mut self.placing, &self.doc) else {
            return;
        };
        let project = doc.editor.project();
        let palette = project.palette().colors();
        let added = stamps::new_entries(&placing.stamp, &choices);
        let choice = modal(ctx, "Stamp colors", "Use", true, |ui| {
            // Many colors, or a long name, scroll, keeping the buttons in
            // view.
            let room = ui.ctx().content_rect().height() - STAMP_COLORS_ROOM;
            let row = ui.spacing().interact_size.y;
            egui::ScrollArea::vertical()
                .id_salt("stamp colors")
                .min_scrolled_height(row)
                .max_height(room.clamp(row, STAMP_COLORS_HEIGHT))
                .show(ui, |ui| {
                    ui.label(format!(
                        "The palette entry each color of {} becomes.",
                        placing.name
                    ));
                    egui::Grid::new("stamp colors")
                        .num_columns(2)
                        .spacing([12.0, 6.0])
                        .show(ui, |ui| {
                            for (color, choice) in placing.stamp.colors().iter().zip(&mut choices) {
                                let shown = scene::display_color(project, *color);
                                panels::swatch(ui, shown, false).on_hover_text(format!(
                                    "Stamp color #{:02X}{:02X}{:02X}, alpha {}",
                                    color.r, color.g, color.b, color.a
                                ));
                                ui.horizontal_wrapped(|ui| {
                                    for (i, &c) in palette.iter().enumerate() {
                                        let index = PaletteIndex(i as u8);
                                        let picked =
                                            matches!(*choice, Choice::Entry(j, _) if j == index);
                                        let shown = scene::display_color(project, c);
                                        if panels::swatch(ui, shown, picked)
                                            .on_hover_text(format!("Entry {i}"))
                                            .clicked()
                                        {
                                            *choice = Choice::Entry(index, c);
                                        }
                                    }
                                    if ui
                                        .selectable_label(*choice == Choice::New, "New")
                                        .on_hover_text("Add the stamp color to the palette")
                                        .clicked()
                                    {
                                        *choice = Choice::New;
                                    }
                                });
                                ui.end_row();
                            }
                        });
                });
            if let Some(limit) = panels::palette_limit(project)
                && palette.len() + added > limit
            {
                ui.colored_label(
                    WARNING,
                    format!("This makes {} of {limit} colors", palette.len() + added),
                );
            }
            false
        });
        match choice {
            Some(true) => placing.choices = Some(choices),
            Some(false) => {
                if placing.choices.is_none() {
                    self.set_tool(Tool::Select);
                }
            }
            None => self.dialog = Some(Dialog::StampColors { choices }),
        }
    }

    fn decomp_dialog(&mut self, ctx: &egui::Context, mut path: String, mut version: String) {
        let filled = !path.trim().is_empty() && !version.trim().is_empty();
        let choice = modal(ctx, "Open decomp", "Open", filled, |ui| {
            let mut enter = false;
            egui::Grid::new("decomp").num_columns(2).show(ui, |ui| {
                ui.label("Checkout");
                ui.horizontal(|ui| {
                    let field = ui.add(
                        egui::TextEdit::singleline(&mut path)
                            .hint_text("path to a built ac-decomp checkout")
                            .desired_width(360.0),
                    );
                    focus_if_none(ui, &field);
                    enter |= entered(ui, &field);
                    if ui.button("Browse…").clicked()
                        && let Some(dir) = rfd::FileDialog::new()
                            .set_title("Open decomp checkout")
                            .pick_folder()
                    {
                        path = dir.display().to_string();
                    }
                });
                ui.end_row();
                ui.label("Game version");
                let field = ui.add(egui::TextEdit::singleline(&mut version).desired_width(120.0));
                enter |= entered(ui, &field);
                ui.end_row();
            });
            enter
        });
        match choice {
            Some(true) => {
                self.decomp_path = path;
                self.version = version;
                self.open_decomp();
                self.offer_import();
            }
            Some(false) => {}
            None => self.dialog = Some(Dialog::OpenDecomp { path, version }),
        }
    }

    fn villager_dialog(&mut self, ctx: &egui::Context, mut form: VillagerForm) {
        let parsed = form.parse();
        let choice = modal(ctx, "New villager", "Apply", parsed.is_ok(), |ui| {
            ui.label(
                "A villager the game doesn't have. It keeps this villager's clothes, \
                 umbrella, house, and voice, and exports as a mod for modded builds.",
            );
            let mut enter = false;
            egui::Grid::new("villager").num_columns(2).show(ui, |ui| {
                let mut field = |ui: &mut egui::Ui, label: &str, text: &mut String, hover: &str| {
                    ui.label(label).on_hover_text(hover);
                    let response = ui.add(egui::TextEdit::singleline(text).desired_width(200.0));
                    focus_if_none(ui, &response);
                    enter |= entered(ui, &response);
                    ui.end_row();
                };
                field(ui, "Name", &mut form.name, "Up to 8 characters");
                field(ui, "Catchphrase", &mut form.catchphrase, "Up to 10 characters");
                ui.label("Personality")
                    .on_hover_text("Picks the villager's dialogue");
                ui.horizontal_wrapped(|ui| {
                    for p in mint_ac::Personality::ALL {
                        ui.selectable_value(&mut form.personality, p, p.key());
                    }
                });
                ui.end_row();
                field(
                    ui,
                    "Mod name",
                    &mut form.mod_name,
                    "The mod's folder in the decomp's mods/, which its C names are made from",
                );
                field(
                    ui,
                    "Villager slot",
                    &mut form.slot,
                    &format!(
                        "0 to {}, which fixes the villager's ID; once a save has met the villager, keep its mod in that slot",
                        mint_ac::VillagerSlot::COUNT - 1
                    ),
                );
            });
            match &parsed {
                Err(why) => {
                    ui.colored_label(WARNING, why);
                }
                Ok(_) => {
                    ui.label(" ");
                }
            }
            enter
        });
        // The form as the dialog left it, edits this frame included.
        match (choice, form.parse()) {
            (Some(true), Ok(villager)) => {
                let Some(doc) = &mut self.doc else { return };
                let applied = doc.editor.edit(|p| {
                    p.set_target_options(villager.with_options(&p.target().options));
                    Ok::<_, std::convert::Infallible>(())
                });
                match applied {
                    Ok(()) => self.tell(format!(
                        "This project now makes new villager {}; File > Export mod writes it to the decomp",
                        villager.name.as_str()
                    )),
                    Err(e) => match e {},
                }
            }
            (Some(false), _) => {}
            // Edits this frame made the form invalid: show why.
            (Some(true), Err(_)) | (None, _) => self.dialog = Some(Dialog::Villager(form)),
        }
    }

    fn title(&self) -> String {
        match &self.doc {
            Some(d) => format!(
                "{}{} — mint-rabbit",
                d.name(),
                if d.editor.dirty() { " *" } else { "" }
            ),
            None => "mint-rabbit".into(),
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // Closing the window with unsaved changes asks first.
        if ctx.input(|i| i.viewport().close_requested()) && self.dirty() && !self.quitting {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.ask(Confirm::Discard(Replace::Quit));
        }
        // Controls wait while a canvas drag is in progress, so nothing (an
        // export, a save) acts on a drag that may still be cancelled.
        let idle = !self.texture_view.dragging();
        egui::Panel::top("menu").show(ui, |ui| {
            ui.add_enabled_ui(idle, |ui| self.menu_bar(ui));
        });
        egui::Panel::bottom("status").show(ui, |ui| self.status_bar(ui));
        if self.doc.is_some() {
            egui::Panel::right("dock")
                .default_size(240.0)
                .size_range(200.0..=420.0)
                .show(ui, |ui| {
                    ui.add_enabled_ui(idle, |ui| self.dock(ui));
                });
        }
        egui::CentralPanel::default().show(ui, |ui| {
            if self.doc.is_none() {
                ui.centered_and_justified(|ui| ui.weak(NOTHING_OPEN));
                return;
            }
            let full = ui.available_rect_before_wrap();
            let half = full.width() * 0.5;
            let left = egui::Rect::from_min_size(full.min, egui::vec2(half - 2.0, full.height()));
            let right =
                egui::Rect::from_min_max(egui::pos2(full.min.x + half + 2.0, full.min.y), full.max);
            ui.scope_builder(egui::UiBuilder::new().max_rect(left), |ui| {
                self.model_view(ui, idle);
            });
            ui.scope_builder(egui::UiBuilder::new().max_rect(right), |ui| {
                self.texture_pane(ui, idle);
            });
        });
        if let Some(picker) = &mut self.picker
            && let Some(v) = picker.show(&ctx)
        {
            self.replace(Replace::Import(Box::new(v)), &ctx);
        }
        while let Ok(why) = self.opener_failed.1.try_recv() {
            self.fail(why);
        }
        // After the views, so a drag released this frame is finished first.
        self.shortcuts(&ctx);
        self.follow_model_file(&ctx);
        self.ask_stamp_colors();
        self.dialogs(&ctx);
        if let Some(message) = self.refusal.take()
            && let Some(d) = &self.doc
        {
            let generation = d.editor.generation();
            self.status = Some(Status::Refused {
                message,
                generation,
            });
        }
        // A continuous edit (a drag, a slider, typing) is one undo step until
        // the pointer is released and no text field has focus.
        if let Some(d) = &mut self.doc
            && !ctx.input(|i| i.pointer.any_down())
            && !ctx.text_edit_focused()
        {
            d.editor.end_gesture();
        }
        // Changes after the Model View was drawn, from the Texture View, its
        // strip, keys, or dialogs, show in the next frame.
        if let Some(d) = &self.doc
            && d.scene_stale()
        {
            ctx.request_repaint();
        }
        let title = self.title();
        if title != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }
    }
}

#[cfg(test)]
mod tests {
    use glam::Vec3;

    use super::*;
    use crate::surface::tests::{OPAQUE, project, square};

    /// A model file read can change the triangles; the surface must follow.
    #[test]
    fn surface_follows_changed_geometry() {
        let one = square(0, 0.0, 0.0, [0.0, 0.0], [1.0, 1.0]);
        let mut doc = Doc::new(project(&[OPAQUE], &one), None, None, 0, false);
        let two = [one, square(0, 2.0, 0.0, [0.0, 0.0], [1.0, 1.0])].concat();
        let meshes = project(&[OPAQUE], &two)
            .model()
            .nodes()
            .iter()
            .map(|n| n.mesh.clone())
            .collect();
        doc.editor.edit(|p| p.set_meshes(meshes)).unwrap();
        doc.refresh_scene(&mut 0, false, false);
        let hit = doc.surface.hit(Vec3::new(2.5, 0.5, 5.0), Vec3::NEG_Z, 10.0);
        assert!(hit.is_some());
    }
}

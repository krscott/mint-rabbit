//! The Model View's animation picker: the open decomp's animations, listed
//! once per decomp.

use std::path::PathBuf;

use eframe::egui;
use mint_ac::Decomp;
use mint_core::Animation;

/// What the picker shows the model in.
pub enum Pick {
    /// The project's pose.
    Pose,
    /// The animation picked, or why it can't be read.
    Animation(Result<Animation, String>),
}

#[derive(Default)]
pub struct AnimationPicker {
    /// The animation names of the decomp at a root.
    listed: Option<(PathBuf, Vec<String>)>,
    search: String,
}

impl AnimationPicker {
    /// The picker, showing `shown`, the animation playing if any; disabled
    /// without a `decomp` to read animations from, which the caller passes
    /// only with a project open. Returns what was picked.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        decomp: Option<&Decomp>,
        shown: Option<&str>,
    ) -> Option<Pick> {
        let mut pick = None;
        ui.add_enabled_ui(decomp.is_some(), |ui| {
            let response = egui::ComboBox::from_id_salt("animation")
                .selected_text(shown.unwrap_or("Pose"))
                .width(140.0)
                .height(320.0)
                // Clicks on the search and scroll bar keep the list open.
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .show_ui(ui, |ui| {
                    if let Some(decomp) = decomp {
                        pick = self.list(ui, decomp, shown);
                    }
                })
                .response;
            response
                .on_hover_text("Play one of the game's villager animations on the model.")
                .on_disabled_hover_text("Open a project and its decomp to play animations.");
        });
        pick
    }

    /// The popup's search and list.
    fn list(&mut self, ui: &mut egui::Ui, decomp: &Decomp, shown: Option<&str>) -> Option<Pick> {
        let root = decomp.root();
        // Listed once per decomp; a failure is tried again while open.
        if self.listed.as_ref().is_none_or(|(r, _)| r != root) {
            match decomp.animations() {
                Ok(names) => self.listed = Some((root.to_owned(), names)),
                Err(e) => {
                    self.listed = None;
                    ui.colored_label(ui.visuals().error_fg_color, e.to_string());
                }
            }
        }
        let search = ui.add(
            egui::TextEdit::singleline(&mut self.search)
                .hint_text("Search")
                .desired_width(f32::INFINITY),
        );
        // Typing goes to the search as soon as the list opens.
        if !search.has_focus() && ui.memory(|m| m.focused().is_none()) {
            search.request_focus();
        }
        let mut pick = None;
        if ui
            .selectable_label(shown.is_none(), "Pose")
            .on_hover_text("The project's pose, without an animation.")
            .clicked()
        {
            pick = Some(Pick::Pose);
        }
        let query = self.search.to_lowercase();
        let names = self.listed.iter().flat_map(|(_, names)| names);
        for name in names.filter(|n| n.contains(&query)) {
            if ui.selectable_label(shown == Some(name), name).clicked() {
                let animation = decomp
                    .animation(name)
                    .map_err(|e| format!("Can't play {name}: {e}"));
                pick = Some(Pick::Animation(animation));
            }
        }
        if pick.is_some() {
            ui.close();
        }
        pick
    }
}

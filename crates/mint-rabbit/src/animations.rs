//! The Model View's animation picker: the open decomp's animations, listed
//! once per decomp.

use std::path::PathBuf;

use eframe::egui;
use mint_ac::Decomp;

/// What the picker shows the model in.
pub enum Pick {
    /// The project's pose.
    Pose,
    /// The animation of this name.
    Animation(String),
}

#[derive(Default)]
pub struct AnimationPicker {
    /// The animation names of the decomp at a root, or why they can't be
    /// listed.
    listed: Option<(PathBuf, Result<Vec<String>, String>)>,
    search: String,
}

impl AnimationPicker {
    /// The picker, showing `shown`, the animation playing if any; disabled
    /// without a `decomp` to read animations from. Returns what was
    /// picked.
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
                .show_ui(ui, |ui| {
                    if let Some(decomp) = decomp {
                        pick = self.list(ui, decomp, shown);
                    }
                })
                .response;
            response
                .on_hover_text("Play one of the game's villager animations on the model.")
                .on_disabled_hover_text("Open the decomp to play its animations.");
        });
        pick
    }

    /// The popup's search and list.
    fn list(&mut self, ui: &mut egui::Ui, decomp: &Decomp, shown: Option<&str>) -> Option<Pick> {
        let root = decomp.root();
        if self.listed.as_ref().is_none_or(|(r, _)| r != root) {
            let names = decomp.animations().map_err(|e| e.to_string());
            self.listed = Some((root.to_owned(), names));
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
        let names = match &self.listed {
            Some((_, Ok(names))) => names,
            Some((_, Err(e))) => {
                ui.colored_label(ui.visuals().error_fg_color, e);
                return pick;
            }
            None => return pick,
        };
        let query = self.search.to_lowercase();
        for name in names.iter().filter(|n| n.contains(&query)) {
            if ui.selectable_label(shown == Some(name), name).clicked() {
                pick = Some(Pick::Animation(name.clone()));
            }
        }
        pick
    }
}

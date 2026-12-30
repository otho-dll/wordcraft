//! What a host that draws its own menus and toolbar reads from the app ([`WordApp::with_host_chrome`]`(false)`).
//!
//! The host runs commands through [`WordApp::run`], as the ribbon does, and reads here what the ribbon shows: the
//! commands with their labels, shortcuts and enabled state, the formatting at the selection, the paragraph's
//! alignment, lists and line spacing, the style and font lists, the zoom and whether the document is saved. Reading
//! runs no command: a command would consume the engine's pending undo joins, as the ribbon notes (`ribbon::home`).

use std::sync::Arc;

use serde_json::Value;
use wordcraft_doc::props::{Align, LineSpacing};
use wordcraft_doc::{Path, StoryRef};

use crate::WordApp;

/// One command as a host lists it in its menus and its command search.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmbedCommand {
    pub id: &'static str,
    /// The label in the interface language.
    pub label: String,
    /// Where the ribbon has it: `Home › Font`, `File`…
    pub location: &'static str,
    /// The default shortcut in the portable form (`Mod+B`, `F7`); empty when there is none.
    pub shortcut: &'static str,
    pub enabled: bool,
}

/// Whether the document is saved, as the title bar tells it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveStatus {
    /// Saved to its file, no change since.
    Saved,
    /// A save is being written in the background.
    Saving,
    /// Changed since the last save.
    Edited,
    /// Never saved to a file.
    NotSaved,
}

/// What the File page would have shown, for a host that draws the chrome to show its own way
/// ([`WordApp::take_host_requests`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostRequest {
    /// File › Print: the host shows its print dialog over the `ui.printSettings`, `ui.printPage` and
    /// `ui.printSubmit` commands.
    Print,
    /// File › Options.
    Options,
    /// Ctrl+click on a link that is no web or email address, as a path to another file: the document alone never
    /// opens one, so the host decides whether it leads somewhere it may open.
    Link(String),
}

/// The paragraph at the selection as the Paragraph group shows it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ParagraphState {
    /// The alignment as it reads on the page (Left and Right swap in a right-to-left paragraph).
    pub align: Align,
    pub bullets: bool,
    pub numbering: bool,
    /// The line spacing as a multiple of single spacing; `None` for an exact or at-least spacing.
    pub line_spacing: Option<f32>,
}

/// A heading of the document's body, for a host's outline.
#[derive(Debug, Clone, PartialEq)]
pub struct EmbedHeading {
    /// The outline level, 1 for Heading 1.
    pub level: u8,
    /// The heading's text, after the number it shows (`2.1 Method`).
    pub text: String,
    /// The heading's paragraph.
    pub path: Path,
}

impl WordApp {
    /// Every command the command search offers, in registry order.
    pub fn embed_commands(&self) -> Vec<EmbedCommand> {
        self.session
            .registry
            .all()
            .iter()
            .filter(|c| !crate::dialogs::NOT_IN_SEARCH.contains(&c.id))
            .map(|c| EmbedCommand {
                id: c.id,
                label: tl!(c.label).to_string(),
                location: c.location,
                shortcut: c.shortcut,
                enabled: self.command_enabled_now(c.id),
            })
            .collect()
    }

    /// Whether command `id` exists and can run now, as the ribbon greys it out.
    pub fn command_enabled_now(&self, id: &str) -> bool {
        crate::app::command_board::command_enabled(self, id)
    }

    /// The formatting at the selection as the ribbon shows it (mixed values are null): `font`, `size`, `bold`,
    /// `italic`, `underline`, `strike`, `color`, `highlight`, `style`, `styleName`…
    pub fn format_state(&self) -> Arc<Value> {
        wordcraft_engine::cmd::format::cached_state(&self.session)
    }

    /// The paragraph at the selection; `None` when the selection is in no paragraph.
    pub fn paragraph_state(&self) -> Option<ParagraphState> {
        self.session.doc.para_at(&self.session.sel.focus)?;
        let p = wordcraft_engine::cmd::para::selection_para(&self.session);
        let lists = wordcraft_engine::cmd::para::list_buttons(&self.session.doc, p.numbering);
        let line_spacing = match p.line_spacing {
            LineSpacing::Multiple(m) => Some(m),
            LineSpacing::AtLeast(_) | LineSpacing::Exactly(_) => None,
        };
        Some(ParagraphState { align: p.align.visual(p.bidi), bullets: lists.bullets, numbering: lists.numbering, line_spacing })
    }

    /// The Styles gallery: (style id, name shown), in gallery order.
    pub fn style_list(&mut self) -> Arc<Vec<(String, String)>> {
        self.previews.style_gallery(&self.session.doc, self.session.rev())
    }

    /// The font families the Font box lists.
    pub fn font_list(&mut self) -> Vec<String> {
        self.previews.families()
    }

    /// The zoom in percent.
    pub fn zoom_percent(&self) -> u32 {
        (self.session.view.zoom * 100.0).round().max(1.0) as u32
    }

    /// Whether the document is saved.
    pub fn save_status(&self) -> SaveStatus {
        if !self.saves_in_flight.is_empty() {
            SaveStatus::Saving
        } else if self.session.dirty {
            SaveStatus::Edited
        } else if self.session.path.is_some() {
            SaveStatus::Saved
        } else {
            SaveStatus::NotSaved
        }
    }

    /// Gives the keyboard back to the page after a click in the host's menus or toolbar.
    pub fn focus_document(&mut self, ctx: &egui::Context) {
        self.canvas.focus_page(ctx);
        self.canvas.focus_page_after_pass();
    }

    /// The Print and Options requests since the last call; with the host's chrome no File page opens for them.
    pub fn take_host_requests(&mut self) -> Vec<HostRequest> {
        self.windows.take_host_requests()
    }

    /// The headings of the document's body, in order. Walks the whole document: a host keeps the list until
    /// `session.rev()` changes.
    pub fn headings(&self) -> Vec<EmbedHeading> {
        let all = crate::panes::nav::nav_headings(&self.session.doc);
        all.into_iter().map(|(path, level, text)| EmbedHeading { level: level.saturating_add(1), text, path }).collect()
    }

    /// The caret's paragraph in the document's body; `None` in a header, a footnote or a text box.
    pub fn caret_paragraph(&self) -> Option<&Path> {
        let at = &self.session.sel.focus;
        (at.story == StoryRef::Body).then_some(&at.path)
    }

    /// Moves the caret to the heading at `path` and shows it at the top of the window.
    pub fn go_to_heading(&mut self, path: &Path, ctx: &egui::Context) {
        crate::panes::nav::go_to(self, ctx, path);
    }

    /// Sheet `sheet` (0-based) of the print job `params` describes (as `ui.printPage` takes them), its longer side
    /// `side` pixels: the picture, the sheet's number and the number of sheets.
    pub fn print_sheet(&mut self, params: &Value, sheet: usize, side: usize) -> Result<(egui::ColorImage, usize, usize), String> {
        crate::print_page::sheet_image(self, params, sheet, side)
    }

    /// Print › Save these pages as PDF…: the save dialog, then the pages `ui.printPage` chose.
    pub fn save_print_pdf(&mut self) {
        self.print_pdf_dialog();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Services;
    use wordcraft_engine::Session;

    fn app() -> WordApp {
        let mut app = WordApp::new(Session::new(wordcraft_engine::doc::Document::new()), Services::default()).with_host_chrome(false);
        let doc = app.session.normal_document();
        app.replace_startup_document(doc);
        app
    }

    #[test]
    fn host_chrome_gets_print_and_options_instead_of_the_file_page() {
        let mut app = app();
        app.run("file.print", serde_json::json!({})).expect("print runs");
        app.run("file.options", serde_json::json!({})).expect("options runs");
        assert_eq!(app.take_host_requests(), [HostRequest::Print, HostRequest::Options]);
        assert!(!app.ui.backstage, "no File page under the host's chrome");
        assert!(app.take_host_requests().is_empty(), "taken once");
        crate::canvas::follow_link(&mut app, "../Notes/Plan.md".into());
        crate::canvas::follow_link(&mut app, "http://".into());
        assert_eq!(app.take_host_requests(), [HostRequest::Link("../Notes/Plan.md".into())], "a broken web address stays here");
    }

    #[test]
    fn host_gets_headings_and_a_print_preview() {
        let mut app = app();
        assert!(app.headings().is_empty());
        app.run("text.insert", serde_json::json!({ "text": "Chapter" })).expect("typing runs");
        app.run("para.style", serde_json::json!({ "style": "Heading1" })).expect("the style applies");
        let headings = app.headings();
        assert_eq!(headings.iter().map(|h| (h.level, h.text.as_str())).collect::<Vec<_>>(), [(1, "Chapter")]);
        assert_eq!(app.caret_paragraph(), Some(&headings[0].path));
        let (image, sheet, sheets) = app.print_sheet(&serde_json::json!({ "range": "all" }), 5, 200).expect("the sheet draws");
        assert_eq!((image.size[1], sheet, sheets), (200, 0, 1), "past the end shows the last sheet");
        assert!(app.print_sheet(&serde_json::json!({ "range": "custom", "pages": "x" }), 0, 200).is_err());
    }

    #[test]
    fn host_reads_commands_and_formatting_without_running_one() {
        let mut app = app();
        let commands = app.embed_commands();
        let bold = commands.iter().find(|c| c.id == "format.bold").expect("Bold is listed");
        assert!(!bold.shortcut.is_empty() && bold.enabled);
        assert!(!commands.iter().any(|c| crate::dialogs::NOT_IN_SEARCH.contains(&c.id)), "search leaves these out, the host too");
        assert_eq!(app.format_state()["bold"], Value::Bool(false));
        assert_eq!(app.save_status(), SaveStatus::NotSaved, "a document with no file is not saved");
        app.run("format.bold", serde_json::json!({})).expect("bold runs");
        assert_eq!(app.format_state()["bold"], Value::Bool(true), "the caret's pending bold shows");
        let para = app.paragraph_state().expect("the caret is in a paragraph");
        assert_eq!(para.align, Align::Left);
        assert!(!para.bullets && !para.numbering);
        assert!(app.style_list().iter().any(|(id, _)| id == "Normal"));
        assert!(app.zoom_percent() > 0);
        if app.session.dirty {
            assert_eq!(app.save_status(), SaveStatus::Edited, "an unsaved edit shows before the file state");
        }
    }
}

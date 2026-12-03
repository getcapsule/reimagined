use crate::player_ui::{dock, material};
use capsule::imports::{self, Cancellation, ImportedCollection};
use iced::{
    Element, Length, Task,
    widget::{column, row, text, text_input},
};
use std::sync::Arc;

#[derive(Debug, Clone)]
pub(in crate::player_ui) enum Msg {
    Open,
    Close,
    Url(String),
    Name(String),
    Fetch,
    Save,
    Preview(u64, Result<Arc<ImportedCollection>, String>),
}
#[derive(Default)]
pub(super) struct Pane {
    pub open: bool,
    pub name: String,
    pub preview: Option<Arc<ImportedCollection>>,
    pub saving: bool,
    url: String,
    loading: bool,
    error: String,
    revision: u64,
    cancel: Cancellation,
}
impl Drop for Pane {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}
impl Pane {
    pub fn update(&mut self, msg: Msg) -> Task<Msg> {
        match msg {
            Msg::Open => {
                self.open = true;
                self.error.clear();
            }
            Msg::Close => {
                self.cancel.cancel();
                self.revision += 1;
                self.loading = false;
                self.open = false;
            }
            Msg::Url(url) => {
                self.cancel.cancel();
                self.revision += 1;
                self.loading = false;
                self.url = url;
                self.preview = None;
                self.error.clear();
            }
            Msg::Name(name) => self.name = name,
            Msg::Fetch if !self.loading => {
                self.cancel.cancel();
                self.cancel = Cancellation::default();
                self.loading = true;
                self.error.clear();
                self.preview = None;
                self.revision += 1;
                let revision = self.revision;
                let url = self.url.clone();
                let cancel = self.cancel.clone();
                return Task::perform(
                    async move { imports::fetch(&url, &cancel).await.map(Arc::new) },
                    move |result| Msg::Preview(revision, result),
                );
            }
            Msg::Preview(revision, result) if revision == self.revision => {
                self.loading = false;
                match result {
                    Ok(preview) => {
                        self.name = preview.title.clone();
                        self.preview = Some(preview);
                    }
                    Err(error) => self.error = error,
                }
            }
            _ => {}
        }
        Task::none()
    }
    pub fn view(&self) -> Element<'_, Msg> {
        let mut content = column![
            material::button("All playlists")
                .style(material::text_button)
                .on_press_maybe((!self.saving).then_some(Msg::Close)),
            text("Import playlist").size(28).font(material::HEADING),
            text("Bring a public playlist from Apple Music, Spotify, or SoundCloud.")
                .size(13)
                .color(material::SECONDARY),
            row![
                text_input("Paste playlist link", &self.url)
                    .style(material::input)
                    .on_input(Msg::Url)
                    .on_submit(Msg::Fetch)
                    .padding([10, 14]),
                material::button(if self.loading {
                    "Reading playlist..."
                } else {
                    "Preview"
                })
                .style(dock::soft_button)
                .on_press_maybe(
                    (!self.loading && !self.url.trim().is_empty() && !self.saving)
                        .then_some(Msg::Fetch)
                )
            ]
            .spacing(10)
        ]
        .spacing(16)
        .width(Length::Fill);
        if !self.error.is_empty() {
            content = content.push(text(&self.error).color(material::SECONDARY));
        }
        if let Some(preview) = &self.preview {
            content = content
                .push(
                    row![
                        text_input("Playlist name", &self.name)
                            .style(material::input)
                            .on_input(Msg::Name)
                            .padding([10, 14]),
                        material::button(if self.saving {
                            "Importing..."
                        } else {
                            "Import playlist"
                        })
                        .style(material::primary_button)
                        .on_press_maybe(
                            (!self.saving
                                && !self.name.trim().is_empty()
                                && !preview.tracks.is_empty())
                            .then_some(Msg::Save)
                        )
                    ]
                    .spacing(10),
                )
                .push(
                    text(format!(
                        "{} tracks / {}",
                        preview.tracks.len(),
                        preview.provider.as_str()
                    ))
                    .size(13)
                    .color(material::SECONDARY),
                );
            let mut rows = column![].spacing(12);
            for warning in preview.warnings.iter().take(5) {
                rows = rows.push(text(warning).size(13).color(material::SECONDARY));
            }
            if preview.warnings.len() > 5 {
                rows = rows.push(
                    text(format!(
                        "{} more import warnings",
                        preview.warnings.len() - 5
                    ))
                    .size(12),
                );
            }
            for track in preview.tracks.iter().take(100) {
                rows = rows.push(
                    column![
                        text(&track.metadata.title).size(15),
                        text(track.metadata.artists.join(" & "))
                            .size(12)
                            .color(material::SECONDARY)
                    ]
                    .spacing(3),
                );
            }
            if preview.tracks.len() > 100 {
                rows = rows.push(
                    text(format!(
                        "{} more tracks will also be imported.",
                        preview.tracks.len() - 100
                    ))
                    .size(13)
                    .color(material::SECONDARY),
                );
            }
            content = content.push(
                material::scrollable(rows.push(iced::widget::Space::new().height(110)))
                    .height(Length::Fill),
            );
        }
        content.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn closed_or_replaced_imports_ignore_stale_previews() {
        let mut pane = Pane::default();
        let _ = pane.update(Msg::Open);
        let _ = pane.update(Msg::Url("https://open.spotify.com/playlist/test".into()));
        let revision = pane.revision;
        let _ = pane.update(Msg::Close);
        let _ = pane.update(Msg::Preview(revision, Err("old error".into())));
        assert!(!pane.open && pane.error.is_empty());
        assert!(pane.cancel.is_cancelled());
    }
}

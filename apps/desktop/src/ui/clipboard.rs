//! Paste images into the active draft. Text stays with the native editor,
//! which owns the caret, selection, and undo stack.
use super::{AppState, chat_view};
use crate::{
    files::{self, PendingFile},
    i18n::t,
};
use dioxus_native::prelude::*;
use sivryn_client_core::protocol::{ChannelId, MessageId};

#[cfg(test)]
tokio::task_local! {
    pub(super) static TEST_IMAGE: arboard::ImageData<'static>;
}

enum Paste {
    #[cfg(windows)]
    Windows(u32),
    #[cfg(any(not(windows), test))]
    Pixels(arboard::ImageData<'static>),
}

fn detect() -> Option<Paste> {
    #[cfg(test)]
    if let Ok(image) = TEST_IMAGE.try_with(Clone::clone) {
        return Some(Paste::Pixels(image));
    }
    #[cfg(windows)]
    {
        use windows::Win32::System::DataExchange::{
            GetClipboardSequenceNumber, IsClipboardFormatAvailable, RegisterClipboardFormatW,
        };
        // Check formats only. Opening and decoding a large screenshot can
        // take several frames and must not run on the window thread.
        const CF_DIBV5: u32 = 17;
        const CF_HDROP: u32 = 15;
        unsafe {
            let png = RegisterClipboardFormatW(windows::core::w!("PNG"));
            [png, CF_DIBV5, CF_HDROP]
                .into_iter()
                .any(|id| id != 0 && IsClipboardFormatAvailable(id).is_ok())
                .then(|| Paste::Windows(GetClipboardSequenceNumber()))
        }
    }
    #[cfg(not(windows))]
    arboard::Clipboard::new().ok()?.get_image().ok().map(Paste::Pixels)
}

pub(super) fn available() -> bool {
    detect().is_some()
}

impl Paste {
    fn prepare(self) -> Result<Vec<PendingFile>, String> {
        let image = match self {
            #[cfg(any(not(windows), test))]
            Self::Pixels(image) => image,
            #[cfg(windows)]
            Self::Windows(sequence) => {
                use windows::Win32::System::DataExchange::GetClipboardSequenceNumber;
                let mut clipboard = arboard::Clipboard::new().map_err(|_| t("chat.paste_error"))?;
                let unchanged = || unsafe { GetClipboardSequenceNumber() == sequence };
                if !unchanged() {
                    return Err(t("chat.paste_error").into());
                }
                if let Ok(paths) = clipboard.get().file_list()
                    && !paths.is_empty()
                    && paths.iter().all(|p| files::mime_for(&p.to_string_lossy()).starts_with("image/"))
                {
                    if !unchanged() {
                        return Err(t("chat.paste_error").into());
                    }
                    return paths.iter().map(|p| files::prepare_path(p)).collect();
                }
                let image = clipboard.get_image().map_err(|_| t("chat.paste_error"))?;
                if !unchanged() {
                    return Err(t("chat.paste_error").into());
                }
                image
            }
        };
        files::prepare_clipboard_image(image).map(|file| vec![file])
    }
}

pub(super) fn paste(mut state: AppState, channel: ChannelId, event: KeyboardEvent) {
    let Some(source) = detect() else { return };
    event.prevent_default();
    if event.is_auto_repeating() {
        return;
    }
    let id = MessageId::new();
    {
        let mut composers = state.composer.write();
        let draft = composers.entry(channel).or_default();
        if draft.editing.is_some() {
            drop(composers);
            state.toast(t("chat.paste_edit"), false);
            return;
        }
        if draft.pasting.is_some() {
            return;
        }
        draft.pasting = Some(id);
    }
    dioxus_core::spawn_forever(async move {
        let result = tokio::task::spawn_blocking(move || source.prepare()).await;
        // A logout or a discarded draft invalidates work still in flight.
        {
            let mut composers = state.composer.write();
            let Some(draft) = composers.get_mut(&channel).filter(|c| c.pasting == Some(id)) else { return };
            draft.pasting = None;
        }
        match result {
            Ok(Ok(files)) => chat_view::add_files(state, channel, files),
            Ok(Err(message)) => state.toast(message, true),
            Err(_) => state.toast(t("chat.paste_error"), true),
        }
    });
}

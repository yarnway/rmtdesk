use rmtdesk_ffi::platform::{clipboard_get_text, clipboard_sequence, clipboard_set_text};
use rmtdesk_proto::session::SessionMsg;

use crate::transport::TransportSender;

pub(super) const MAX_CLIPBOARD_BYTES: usize = 64 * 1024;

pub(super) struct ClipboardSync {
    last_seq: u32,
    last_remote_clip: String,
}

impl ClipboardSync {
    pub(super) fn new() -> Self {
        Self {
            last_seq: clipboard_sequence(),
            last_remote_clip: String::new(),
        }
    }

    pub(super) async fn sync_local_if_changed(&mut self, sender: &TransportSender) {
        let seq = clipboard_sequence();
        if seq == self.last_seq {
            return;
        }
        self.last_seq = seq;
        let Ok(Ok(text)) = tokio::task::spawn_blocking(clipboard_get_text).await else {
            return;
        };
        if !text.is_empty() && text.len() <= MAX_CLIPBOARD_BYTES && text != self.last_remote_clip {
            self.last_remote_clip = text.clone();
            let _ = sender.send_control(&SessionMsg::ClipboardText(text)).await;
        }
    }

    pub(super) async fn apply_remote(&mut self, text: String) {
        if text.is_empty() || text.len() > MAX_CLIPBOARD_BYTES || text == self.last_remote_clip {
            return;
        }
        self.last_remote_clip = text.clone();
        if let Ok(seq) = tokio::task::spawn_blocking(move || {
            let _ = clipboard_set_text(&text);
            clipboard_sequence()
        })
        .await
        {
            self.last_seq = seq;
        }
    }

    pub(super) fn record_sent(&mut self, text: String) {
        self.last_remote_clip = text;
    }
}

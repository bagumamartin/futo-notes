//! Modal dialogs. `confirm()` is the app-wide destructive-action gate
//! (docs/spec/app.md): call sites await the answer, the workspace renders
//! the modal. Replaces Tauri's `ask()`.

use futures::channel::oneshot;
use gpui::{Context, SharedString};

pub struct ConfirmDialog {
    pub title: SharedString,
    pub body: SharedString,
    pub confirm_label: SharedString,
    pub destructive: bool,
    responder: Option<oneshot::Sender<bool>>,
}

#[derive(Default)]
pub struct DialogState {
    confirm: Option<ConfirmDialog>,
}

impl DialogState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn active_confirm(&self) -> Option<&ConfirmDialog> {
        self.confirm.as_ref()
    }

    pub fn is_open(&self) -> bool {
        self.confirm.is_some()
    }

    /// Show a confirm dialog; the returned receiver resolves with the
    /// user's answer (dropping an unanswered dialog resolves false at the
    /// call site via RecvError).
    pub fn confirm(
        &mut self,
        title: impl Into<SharedString>,
        body: impl Into<SharedString>,
        confirm_label: impl Into<SharedString>,
        destructive: bool,
        cx: &mut Context<Self>,
    ) -> oneshot::Receiver<bool> {
        let (tx, rx) = oneshot::channel();
        // A newer dialog replaces an unanswered one (its receiver errors).
        self.confirm = Some(ConfirmDialog {
            title: title.into(),
            body: body.into(),
            confirm_label: confirm_label.into(),
            destructive,
            responder: Some(tx),
        });
        cx.notify();
        rx
    }

    pub fn resolve_confirm(&mut self, answer: bool, cx: &mut Context<Self>) {
        if let Some(mut dialog) = self.confirm.take() {
            if let Some(tx) = dialog.responder.take() {
                tx.send(answer).ok();
            }
        }
        cx.notify();
    }
}

//! Transient toasts: ~3s, one visible at a time, FIFO queue
//! (docs/spec/app.md "Feedback").

use gpui::{Context, Timer};
use std::time::Duration;

const TOAST_DURATION: Duration = Duration::from_secs(3);

#[derive(Default)]
pub struct ToastState {
    queue: Vec<String>,
    /// Monotonic id so a stale dismiss timer can't pop a newer toast.
    generation: u64,
}

impl ToastState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn current(&self) -> Option<&str> {
        self.queue.first().map(String::as_str)
    }

    pub fn show(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        self.queue.push(message.into());
        if self.queue.len() == 1 {
            self.arm_timer(cx);
        }
        cx.notify();
    }

    fn arm_timer(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        let generation = self.generation;
        cx.spawn(async move |this, cx| {
            Timer::after(TOAST_DURATION).await;
            this.update(cx, |this, cx| {
                if this.generation == generation && !this.queue.is_empty() {
                    this.queue.remove(0);
                    if !this.queue.is_empty() {
                        this.arm_timer(cx);
                    }
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }
}

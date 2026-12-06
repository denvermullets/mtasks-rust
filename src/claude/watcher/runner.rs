//! Runs the watcher on its own clock and wires it into iced.
//!
//! One `Subscription::run` stream, like the Terminal wake channel: it hands
//! the app a `CommandSender` once, then sends `Event`s, and only when
//! something changed. There is no iced timer for Claude; this task sleeps
//! until the watcher's next due scan or the next command.

use super::{Command, Event, Watcher, WatcherConfig};
use iced::futures::channel::mpsc;
use iced::futures::{SinkExt, Stream, StreamExt};
use std::time::Instant;

/// How the app talks to the running watcher.
#[derive(Debug, Clone)]
pub struct CommandSender(mpsc::UnboundedSender<Command>);

impl CommandSender {
    /// Never blocks; a watcher that has gone away just drops the command.
    pub fn send(&self, command: Command) {
        let _ = self.0.unbounded_send(command);
    }
}

/// What the subscription yields.
#[derive(Debug, Clone)]
pub enum Output {
    /// Sent once, first: the way to send commands.
    Ready(CommandSender),
    Event(Event),
}

/// The production watcher (`~/.claude`, the app's data folder).
/// It records every session in the Session archive (the app's database).
pub fn stream() -> impl Stream<Item = Output> {
    run_with(|| {
        Watcher::new(WatcherConfig::production()).with_archive(std::sync::Arc::new(crate::db::connection::open))
    })
}

/// A watcher for `config` as a stream. Never ends.
#[allow(dead_code)]
pub fn run(config: WatcherConfig) -> impl Stream<Item = Output> {
    run_with(move || Watcher::new(config.clone()))
}

fn run_with(make: impl FnOnce() -> Watcher + Send + 'static) -> impl Stream<Item = Output> {
    iced::stream::channel(16, move |mut out: mpsc::Sender<Output>| async move {
        let (tx, mut commands) = mpsc::unbounded();
        if out.send(Output::Ready(CommandSender(tx))).await.is_err() {
            return;
        }
        let mut watcher = Some(make());
        let start = Instant::now();
        loop {
            let Some(w) = watcher.as_mut() else { return };
            // Sleep until the next due read, or a command, whichever is first.
            let wait = w.next_due().saturating_sub(start.elapsed());
            match tokio::time::timeout(wait, commands.next()).await {
                Ok(Some(command)) => w.command(command, start.elapsed()),
                Ok(None) => return,
                Err(_) => {}
            }
            let Some(mut w) = watcher.take() else { return };
            if start.elapsed() < w.next_due() {
                watcher = Some(w);
                continue;
            }
            // The read touches files: keep it off the async workers.
            let now = start.elapsed();
            let Ok((w, events)) = tokio::task::spawn_blocking(move || {
                let events = w.tick(now);
                (w, events)
            })
            .await
            else {
                return;
            };
            watcher = Some(w);
            for event in events {
                if out.send(Output::Event(event)).await.is_err() {
                    return;
                }
            }
        }
    })
}

use crate::app::Rustio;
use std::sync::{
    Arc, Mutex,
    mpsc::{self, Receiver, Sender},
};
use std::thread;

type Job = Box<dyn FnOnce() + Send>;
type Update = Box<dyn FnOnce(&mut Rustio) + Send>;

struct Pool {
    sender: Sender<Job>,
}

impl Pool {
    fn new(count: usize) -> Self {
        let (sender, rx) = mpsc::channel::<Job>();
        let rx = Arc::new(Mutex::new(rx));
        for _ in 0..count {
            let rx = rx.clone();
            thread::spawn(move || {
                loop {
                    let Ok(job) = rx.lock().unwrap().recv() else {
                        break;
                    };
                    job();
                }
            });
        }
        Self { sender }
    }
}

pub enum Group {
    Playback,
    Browse,
    Covers,
    Transfers,
    Write,
}

pub struct Workers {
    playback: Pool,
    browse: Pool,
    covers: Pool,
    transfers: Pool,
    write: Pool,
    tx: Sender<Update>,
    pub rx: Receiver<Update>,
    ctx: egui::Context,
    generation: Arc<()>,
}

impl Workers {
    pub fn new(ctx: egui::Context) -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            playback: Pool::new(1),
            browse: Pool::new(4),
            covers: Pool::new(3),
            transfers: Pool::new(2),
            write: Pool::new(1),
            tx,
            rx,
            ctx,
            generation: Arc::new(()),
        }
    }
    pub fn reset(&mut self) {
        self.generation = Arc::new(());
    }

    // Ordering matters when switching away and back to the same account, or
    // exiting immediately after a queue edit. Only wait for the serial writer.
    pub fn flush_writes(&self) {
        let (done, wait) = mpsc::channel();
        if self
            .write
            .sender
            .send(Box::new(move || {
                let _ = done.send(());
            }))
            .is_ok()
        {
            let _ = wait.recv();
        }
    }

    pub fn run<T: Send + 'static>(
        &self,
        group: Group,
        work: impl FnOnce() -> T + Send + 'static,
        finish: impl FnOnce(&mut Rustio, T) + Send + 'static,
    ) {
        let pool = match group {
            Group::Playback => &self.playback,
            Group::Browse => &self.browse,
            Group::Covers => &self.covers,
            Group::Transfers => &self.transfers,
            Group::Write => &self.write,
        };
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        let generation = Arc::downgrade(&self.generation);
        let _ = pool.sender.send(Box::new(move || {
            if generation.upgrade().is_none() && !matches!(group, Group::Write) {
                return;
            }
            let result = work();
            let _ = tx.send(Box::new(move |app| {
                if generation.upgrade().is_some() {
                    finish(app, result);
                }
            }));
            // The UI can be waiting at the write barrier while holding the egui lock.
            if !matches!(group, Group::Write) {
                ctx.request_repaint();
            }
        }));
    }
}

impl Drop for Workers {
    fn drop(&mut self) {
        self.flush_writes();
    }
}

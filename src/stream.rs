//! Bounded, cancellable sibling-group pipeline. File I/O never queues behind
//! a slow HTTP server. Only the frame thread publishes completed groups.
use crate::{planet::ElevationLayer, tiles::*};
use std::{
    collections::HashMap,
    io,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender, SyncSender},
    },
    thread,
};

pub struct Group {
    pub tiles: [Tile; 4],
    pub summaries: [Summary; 4],
    // A disk entry remains pinned while any resident references this group.
    pub _pin: Option<Arc<()>>,
}
pub type Decode = Box<dyn FnOnce() -> io::Result<Group> + Send>;
type Download = Box<dyn FnOnce() -> io::Result<Decode> + Send>;
pub enum Work {
    Local(Decode),
    Download(Download),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Request {
    pub layer: ElevationLayer,
    pub generation: u64,
    pub key: Key,
    pub serial: u64,
}
pub type Reply = (Request, io::Result<Group>);
#[derive(Clone)]
pub struct Ticket {
    pub request: Request,
    pub cancelled: Arc<AtomicBool>,
}
impl Ticket {
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }
    fn active(&self) -> bool {
        !self.cancelled.load(Ordering::Acquire)
    }
}

pub const IN_FLIGHT: usize = 32;
pub static STATS: AtomicBool = AtomicBool::new(false);
pub fn diagnostics() -> bool {
    STATS.load(Ordering::Relaxed)
}
type Task<T> = (Ticket, T);

fn process<T: Send + 'static>(
    name: &str,
    rx: Arc<Mutex<Receiver<Task<T>>>>,
    replies: Sender<Reply>,
    run: impl Fn(Ticket, T) -> io::Result<()> + Send + 'static,
) -> thread::JoinHandle<()> {
    thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            loop {
                let task = rx.lock().unwrap().recv();
                let Ok((ticket, work)) = task else { break };
                if ticket.active()
                    && let Err(e) = run(ticket.clone(), work)
                {
                    let _ = replies.send((ticket.request, Err(e)));
                }
            }
        })
        .expect("terrain worker")
}

pub struct Pipeline {
    requests: Option<SyncSender<Task<()>>>,
    reader: Option<thread::JoinHandle<()>>,
    decoders: Vec<thread::JoinHandle<()>>,
    pub replies: Receiver<Reply>,
    pub pending: HashMap<Key, Ticket>,
    serial: u64,
    cancelled: usize,
    peak: usize,
}

impl Pipeline {
    pub fn new(source: Arc<dyn TileSource>) -> Self {
        let (requests, rx) = mpsc::sync_channel(IN_FLIGHT);
        let (network, downloads) = mpsc::sync_channel(IN_FLIGHT);
        let (decode, jobs) = mpsc::sync_channel(IN_FLIGHT);
        let (tx, replies) = mpsc::channel();
        let jobs = Arc::new(Mutex::new(jobs));
        let downloads = Arc::new(Mutex::new(downloads));
        let decode = Arc::new(decode);
        let mut decoders = Vec::new();
        for _ in 0..2 {
            let done = tx.clone();
            decoders.push(process(
                "decode",
                jobs.clone(),
                tx.clone(),
                move |t, job: Decode| {
                    let group = job()?;
                    if t.active() {
                        let _ = done.send((t.request, Ok(group)));
                    }
                    Ok(())
                },
            ));
        }
        for _ in 0..4 {
            let ready = Arc::downgrade(&decode);
            process(
                "download",
                downloads.clone(),
                tx.clone(),
                move |t, fetch: Download| {
                    let data = fetch()?;
                    if t.active()
                        && let Some(ready) = ready.upgrade()
                    {
                        ready
                            .try_send((t, data))
                            .map_err(|_| io::ErrorKind::WouldBlock)?;
                    }
                    Ok(())
                },
            );
        }
        let reader = process("directory", Arc::new(Mutex::new(rx)), tx, move |t, ()| {
            match source.clone().fetch(t.request.key, t.cancelled.clone())? {
                Work::Local(job) => decode
                    .try_send((t, job))
                    .map_err(|_| io::ErrorKind::WouldBlock)?,
                Work::Download(work) => network
                    .try_send((t, work))
                    .map_err(|_| io::ErrorKind::WouldBlock)?,
            }
            Ok(())
        });
        Self {
            requests: Some(requests),
            reader: Some(reader),
            decoders,
            replies,
            pending: HashMap::new(),
            serial: 0,
            cancelled: 0,
            peak: 0,
        }
    }
    pub fn schedule(&mut self, layer: ElevationLayer, generation: u64, wanted: &[Key]) {
        let wanted = &wanted[..wanted.len().min(IN_FLIGHT)];
        self.pending.retain(|key, t| {
            if wanted.contains(key) {
                return true;
            }
            t.cancel();
            self.cancelled += 1;
            false
        });
        for &key in wanted {
            if self.pending.contains_key(&key) {
                continue;
            }
            self.serial += 1;
            let ticket = Ticket {
                request: Request {
                    layer,
                    generation,
                    key,
                    serial: self.serial,
                },
                cancelled: Arc::default(),
            };
            if self
                .requests
                .as_ref()
                .unwrap()
                .try_send((ticket.clone(), ()))
                .is_err()
            {
                break;
            }
            self.pending.insert(key, ticket);
        }
        self.peak = self.peak.max(self.pending.len());
    }
}

impl Drop for Pipeline {
    fn drop(&mut self) {
        for ticket in self.pending.values() {
            ticket.cancel()
        }
        self.requests.take();
        // The reader only performs local reads. Network tasks own no view
        // or source, and late replies have nowhere to go after a switch.
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
        for worker in self.decoders.drain(..) {
            let _ = worker.join();
        }
        if diagnostics() {
            eprintln!(
                "terrain scheduled={} cancelled={} peak={}",
                self.serial, self.cancelled, self.peak
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    // A blocked download must never hold up another request, the reader
    // or destruction of its source. Force a turn away and back to the
    // same parent while its original response is still in flight.
    struct Stalled {
        started: Sender<()>,
        release: Arc<Mutex<Receiver<()>>>,
        first: AtomicBool,
    }
    impl TileSource for Stalled {
        fn summary(&self, _: Key) -> Option<Summary> {
            unreachable!()
        }
        fn read(&self, _: Key) -> io::Result<Tile> {
            unreachable!()
        }
        fn fetch(self: Arc<Self>, _: Key, _: Arc<AtomicBool>) -> io::Result<Work> {
            if !self.first.swap(false, Ordering::Relaxed) {
                return Err(io::ErrorKind::NotFound.into());
            }
            let release = self.release.clone();
            let started = self.started.clone();
            Ok(Work::Download(Box::new(move || {
                started.send(()).unwrap();
                release
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap();
                Err(io::ErrorKind::InvalidData.into())
            })))
        }
    }

    #[test]
    fn cancel_deduplicate_and_replace_in_flight() {
        let (started, wait) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let source = Arc::new(Stalled {
            started,
            release: Arc::new(Mutex::new(gate)),
            first: AtomicBool::new(true),
        });
        let weak = Arc::downgrade(&source);
        let mut pipe = Pipeline::new(source);
        let key = Key::root(1);
        let layer = crate::bodies::DRY.layer;
        pipe.schedule(layer, 1, &[key, key]);
        wait.recv_timeout(Duration::from_secs(2)).unwrap();
        let first = pipe.pending[&key].clone();
        pipe.schedule(layer, 1, &[key]);
        assert_eq!(pipe.serial, 1);
        pipe.schedule(layer, 1, &[]);
        assert!(!first.active());
        pipe.schedule(layer, 1, &[key]);
        let (next, result) = pipe.replies.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(next, pipe.pending[&key].request);
        assert_ne!(next.serial, first.request.serial);
        assert!(matches!(result,Err(e) if e.kind()==io::ErrorKind::NotFound));
        drop(pipe);
        assert!(weak.upgrade().is_none());
        release.send(()).unwrap();
    }
}

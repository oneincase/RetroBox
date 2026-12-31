//! 每条队列只有一个后台线程，每种任务最多保留一个待执行请求。
//! 高频界面刷新取最新快照，带副作用的网络操作在执行期间合并重复点击。
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, OnceLock};

type Work = Box<dyn FnOnce() + Send>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Task {
    SyncSlot,
    Resolve,
    SyncAll,
    Restore,
    Rotate,
    Unpair,
    Pair,
    SaveDav,
    TestDav,
    LocalDir,
    Backups,
    InspectSlots,
    ModConflicts,
    Bios,
    Covers,
    CoverMode,
    Metadata,
    PairedDevices,
}

#[derive(Default)]
struct Queue {
    active: Option<Task>,
    jobs: VecDeque<(Task, Work)>,
}

impl Queue {
    fn push(&mut self, task: Task, work: Work) {
        if self.active == Some(task)
            && matches!(
                task,
                Task::Rotate | Task::TestDav | Task::Unpair | Task::Covers | Task::PairedDevices
            )
        {
            return;
        }
        if let Some(i) = self.jobs.iter().position(|(t, _)| *t == task) {
            self.jobs.remove(i);
        }
        self.jobs.push_back((task, work));
    }
}

#[derive(Default)]
struct Lane {
    state: Mutex<Queue>,
    ready: Condvar,
}

impl Lane {
    fn start(name: &str) -> Arc<Self> {
        let lane = Arc::new(Self::default());
        let worker = lane.clone();
        std::thread::Builder::new()
            .name(name.to_owned())
            .spawn(move || loop {
                let mut state = worker.state.lock().unwrap();
                state.active = None;
                while state.jobs.is_empty() {
                    state = worker.ready.wait(state).unwrap();
                }
                let (task, work) = state.jobs.pop_front().unwrap();
                state.active = Some(task);
                drop(state);
                if std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).is_err() {
                    eprintln!("background task {task:?} panicked");
                }
            })
            .expect("background worker");
        lane
    }
}

pub(crate) fn submit(task: Task, work: impl FnOnce() + Send + 'static) {
    static SYNC: OnceLock<Arc<Lane>> = OnceLock::new();
    static LIBRARY: OnceLock<Arc<Lane>> = OnceLock::new();
    static INSPECT: OnceLock<Arc<Lane>> = OnceLock::new();
    let lane = match task {
        Task::Covers | Task::CoverMode | Task::Metadata => {
            LIBRARY.get_or_init(|| Lane::start("retrobox-covers"))
        }
        Task::ModConflicts | Task::InspectSlots | Task::Backups | Task::Bios => {
            INSPECT.get_or_init(|| Lane::start("retrobox-inspect"))
        }
        _ => SYNC.get_or_init(|| Lane::start("retrobox-sync")),
    };
    lane.state.lock().unwrap().push(task, Box::new(work));
    lane.ready.notify_one();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pending_refresh_uses_latest_snapshot_and_rotation_never_queues_twice() {
        let mut q = Queue {
            active: Some(Task::Rotate),
            ..Default::default()
        };
        let seen = Arc::new(Mutex::new(0));
        for i in 1..=100 {
            q.push(Task::Rotate, Box::new(|| panic!("duplicate")));
            let seen = seen.clone();
            q.push(
                Task::InspectSlots,
                Box::new(move || *seen.lock().unwrap() = i),
            );
        }
        assert_eq!(q.jobs.len(), 1);
        q.jobs.pop_front().unwrap().1();
        assert_eq!(*seen.lock().unwrap(), 100);
    }
}

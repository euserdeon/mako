//! Threads for work that waits for others: for an app that may not answer for minutes, or for
//! Windows, which may never come back from it.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// How long a thread with nothing to do stays for the next work.
const REST: Duration = Duration::from_secs(10);

struct Line<J> {
    jobs: VecDeque<J>,
    /// Threads waiting for work.
    idle: usize,
    threads: usize,
}

/// Threads that take work in turn. A burst uses those there are; with all of them held up one more
/// starts, so what never answers keeps nothing waiting but its own thread. With no work they go.
pub(crate) struct Crew<J> {
    shared: Arc<(Mutex<Line<J>>, Condvar)>,
    name: &'static str,
    work: fn(J),
}

impl<J: Send + 'static> Crew<J> {
    pub(crate) fn new(name: &'static str, work: fn(J)) -> Self {
        let line = Line { jobs: VecDeque::new(), idle: 0, threads: 0 };
        Self { shared: Arc::new((Mutex::new(line), Condvar::new())), name, work }
    }

    /// Has `job` done, in the place of one still waiting that is the `same`. Whether there is a
    /// thread for it.
    pub(crate) fn put(&self, job: J, same: impl Fn(&J) -> bool) -> bool {
        let (_, wake) = &*self.shared;
        let mut line = locked(&self.shared);
        if let Some(waiting) = line.jobs.iter_mut().find(|waiting| same(waiting)) {
            *waiting = job;
            return true;
        }
        line.jobs.push_back(job);
        if line.idle < line.jobs.len() {
            let (shared, work) = (Arc::clone(&self.shared), self.work);
            let thread = std::thread::Builder::new().name(self.name.into());
            if thread.spawn(move || work_on(&shared, work)).is_ok() {
                line.threads += 1;
            } else if line.threads == 0 {
                line.jobs.pop_back();
                return false;
            }
        }
        wake.notify_one();
        true
    }
}

impl<J> Drop for Crew<J> {
    fn drop(&mut self) {
        // Its threads are not waited for: they end by themselves, and one may be held up.
        locked(&self.shared).jobs.clear();
    }
}

fn locked<J>(shared: &(Mutex<Line<J>>, Condvar)) -> MutexGuard<'_, Line<J>> {
    shared.0.lock().unwrap_or_else(PoisonError::into_inner)
}

fn work_on<J>(shared: &(Mutex<Line<J>>, Condvar), work: fn(J)) {
    let mut line = locked(shared);
    loop {
        if let Some(job) = line.jobs.pop_front() {
            drop(line);
            work(job);
            line = locked(shared);
            continue;
        }
        line.idle += 1;
        let (back, waited) = shared.1.wait_timeout(line, REST).unwrap_or_else(PoisonError::into_inner);
        line = back;
        line.idle -= 1;
        if waited.timed_out() && line.jobs.is_empty() {
            line.threads -= 1;
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{Receiver, Sender, channel};

    const SOON: Duration = Duration::from_secs(5);

    /// Says its number, then waits to be let go if it has to be.
    type Told = (u32, Sender<u32>, Option<Receiver<()>>);

    fn tell((number, to, held): Told) {
        let _ = to.send(number);
        if let Some(held) = held {
            let _ = held.recv();
        }
    }

    #[test]
    fn what_never_answers_holds_up_nothing_else() {
        let crew = Crew::new("test-crew", tell as fn(Told));
        let (to, said) = channel();
        let mut holds = Vec::new();
        for number in 0..4 {
            let (hold, held) = channel();
            holds.push(hold);
            assert!(crew.put((number, to.clone(), Some(held)), |_| false));
            assert_eq!(said.recv_timeout(SOON), Ok(number));
        }
        assert!(crew.put((9, to, None), |_| false));
        assert_eq!(said.recv_timeout(SOON), Ok(9), "with four of them held up");
        assert_eq!(locked(&crew.shared).threads, 5);
    }

    #[test]
    fn one_thread_does_what_comes_one_after_the_other() {
        let crew = Crew::new("test-crew", tell as fn(Told));
        let (to, said) = channel();
        for number in 0..20 {
            assert!(crew.put((number, to.clone(), None), |_| false));
            assert_eq!(said.recv_timeout(SOON), Ok(number));
            while locked(&crew.shared).idle == 0 {
                std::thread::yield_now();
            }
        }
        assert_eq!(locked(&crew.shared).threads, 1);
    }

    #[test]
    fn a_newer_job_takes_the_place_of_the_same_one_still_waiting() {
        let crew = Crew::new("test-crew", tell as fn(Told));
        let (to, _said) = channel();
        // As if a thread were about to take them.
        locked(&crew.shared).idle = 10;
        for number in [10, 20, 10] {
            assert!(crew.put((number, to.clone(), None), |waiting| waiting.0 == number));
        }
        let waiting: Vec<_> = locked(&crew.shared).jobs.iter().map(|job| job.0).collect();
        assert_eq!(waiting, [10, 20]);
    }
}

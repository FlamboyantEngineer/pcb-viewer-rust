//! STEP files read in a process of their own. This program is its own worker, for which it needs a `main`:
//! the usual one of a test program prints to the output that the answer goes to.
#![allow(missing_docs, reason = "a test file has no public items to document")]

#[cfg(all(feature = "step", not(target_arch = "wasm32")))]
#[path = "support/iges.rs"]
#[allow(dead_code, reason = "each test file uses a part of it")]
mod iges;
#[cfg(all(feature = "step", not(target_arch = "wasm32")))]
#[path = "support/solid.rs"]
#[allow(dead_code, reason = "each test file uses a part of it")]
mod solid;

#[cfg(all(feature = "step", not(target_arch = "wasm32")))]
mod tests {
    use std::io::{Read, stdin, stdout};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    use ecad_model::board::ModelFormat;
    use pcb_scene3d::loaders::{ModelError, read_bytes};
    use pcb_scene3d::step::worker::{Worker, WorkerError, serve};
    use pcb_scene3d::step::{TOLERANCE_MM, parts, read, set_reader};

    use super::{iges, solid};

    /// What this program does when it is started as a worker.
    pub fn work(how: &str) -> std::io::Result<()> {
        match how {
            "--serve" => serve(stdin().lock(), stdout().lock()),
            // It takes the file, says nothing and goes on until it is ended.
            "--hang" => {
                stdin().lock().read_to_end(&mut Vec::new())?;
                let (_open, never) = std::sync::mpsc::channel::<()>();
                never.recv().map_err(std::io::Error::other)
            }
            "--noise" => {
                println!("no model, and too short");
                Ok(())
            }
            _ => Err(std::io::ErrorKind::InvalidInput.into()),
        }
    }

    fn worker(how: &str) -> Worker {
        Worker::new(std::env::current_exe().unwrap(), [how])
    }

    /// PV-MOD-7.6
    fn the_answer_is_the_one_of_this_process() {
        let go = AtomicBool::new(false);
        let step = solid::housing(true, &[]).step.into_bytes();
        let worker = worker("--serve");
        let model = worker.model(&step, TOLERANCE_MM, &go).unwrap();
        assert_eq!(Ok(model), read(&step, TOLERANCE_MM));
        assert_eq!(worker.parts(&step, &go).unwrap(), parts(&step).unwrap());
        let mut file = iges::Iges::new();
        file.loose(&iges::block([0.0; 3], [1.0; 3]));
        let file = file.file().into_bytes();
        let model = worker.model(&file, TOLERANCE_MM, &go).unwrap();
        assert_eq!(Ok(model), read_bytes(&file, ModelFormat::Iges));

        let empty = b"ISO-10303-21;HEADER;ENDSEC;DATA;ENDSEC;";
        let refused = |bytes: &[u8]| match worker.model(bytes, TOLERANCE_MM, &go) {
            Err(WorkerError::Model(why)) => why,
            other => panic!("{other:?}"),
        };
        assert_eq!(refused(empty), ModelError::Empty);
        assert_eq!(refused(b"no model"), ModelError::Damaged);
        let refused = worker.parts(empty, &go).unwrap_err();
        assert_eq!(ModelError::from(refused), ModelError::Empty);
    }

    /// PV-IGES-6.4
    fn a_surface_pole_survives_both_worker_answers() {
        // The two rows of this quadratic patch end at the same pole (0, 0, 2).
        // Its tangent across the rows vanishes there.
        let mut file = iges::Iges::new();
        file.add(
            128,
            0,
            concat!(
                "2,1,2,1,0,0,1,0,0,",
                "0,0,0,1,1,1,0,0,1,1,",
                "1,1,1,1,1,1,",
                "-1,0,0,0,0,1,0,0,2,",
                "1,0,0,0,3,0,0,0,2,",
                "0,1,0,1",
            ),
        );
        let bytes = file.file().into_bytes();
        let go = AtomicBool::new(false);
        let worker = worker("--serve");
        let model = worker.model(&bytes, TOLERANCE_MM, &go).unwrap();
        let parts = worker.parts(&bytes, &go).unwrap();
        let pole = [0.0, 0.0, 2.0];
        assert!(model.meshes.iter().any(|m| m.positions.contains(&pole)));
        assert!(parts.iter().any(|p| p.mesh.positions.contains(&pole)));
    }

    /// Counts when it is let go.
    struct Held(Arc<AtomicUsize>);

    impl Drop for Held {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// PV-MOD-7.7
    fn a_stop_and_the_deadline_end_the_process() {
        // More than a pipe holds.
        let bytes = vec![b' '; 1 << 20];
        let mut worker = worker("--hang");
        let ended = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&ended);
        worker.on_spawn = Some(Arc::new(move |_| Ok(Box::new(Held(Arc::clone(&count))))));
        worker.limits.time = Duration::from_millis(300);
        let start = Instant::now();
        let late = worker.model(&bytes, TOLERANCE_MM, &AtomicBool::new(false));
        assert!(matches!(late, Err(WorkerError::TimedOut)), "{late:?}");
        worker.limits.time = Duration::from_mins(5);
        let stop = AtomicBool::new(false);
        let stopped = std::thread::scope(|scope| {
            let work = scope.spawn(|| worker.parts(&bytes, &stop));
            stop.store(true, Ordering::Release);
            work.join().unwrap()
        });
        assert!(matches!(stopped, Err(WorkerError::Stopped)), "{stopped:?}");
        assert!(start.elapsed() < Duration::from_mins(1));
        assert!((1..=2).contains(&ended.load(Ordering::Relaxed)));

        worker.on_spawn = Some(Arc::new(|_| Err(std::io::ErrorKind::OutOfMemory.into())));
        let held = worker.parts(b"", &AtomicBool::new(false));
        assert!(matches!(held, Err(WorkerError::Process(_))), "{held:?}");
    }

    /// PV-MOD-7.7
    fn a_process_that_fails_is_told_from_a_file_that_is_refused() {
        let go = AtomicBool::new(false);
        for how in ["--noise", "--crash"] {
            let failed = worker(how).model(b"any", TOLERANCE_MM, &go);
            assert!(
                matches!(failed, Err(WorkerError::Process(_))),
                "{how}: {failed:?}"
            );
        }
        let crashed = worker("--crash").parts(b"any", &go).unwrap_err();
        assert!(crashed.to_string().contains("exit"), "{crashed}");
        let nowhere = Worker::new("no/such/program", [""; 0]).parts(b"", &go);
        assert!(matches!(nowhere, Err(WorkerError::Process(_))));
    }

    /// PV-MOD-7.7
    fn a_file_or_an_answer_over_a_limit_is_too_large() {
        let go = AtomicBool::new(false);
        let step = solid::housing(true, &[]).step.into_bytes();
        let mut worker = worker("--serve");
        worker.limits.output = 1000;
        let large = worker.model(&step, TOLERANCE_MM, &go).unwrap_err();
        assert_eq!(
            ModelError::from(large),
            ModelError::TooLarge("decoded size")
        );
        worker.limits.input = 1000;
        let large = worker.model(&step, TOLERANCE_MM, &go).unwrap_err();
        assert_eq!(ModelError::from(large), ModelError::TooLarge("bytes"));
    }

    /// PV-MOD-7.4. The last one, since the reader stays.
    fn a_worker_reads_for_all_loaders() {
        let step = solid::housing(true, &[]).step.into_bytes();
        let model = read_bytes(&step, ModelFormat::Step);
        let failures = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&failures);
        let told = move |_: &WorkerError| {
            count.fetch_add(1, Ordering::Relaxed);
        };
        let calls = Arc::new(AtomicUsize::new(0));
        let mut worker = worker("--serve");
        let started = Arc::clone(&calls);
        worker.on_spawn = Some(Arc::new(move |_| {
            // The third process is not to be had.
            let n = started.fetch_add(1, Ordering::Relaxed);
            let has = n < 2;
            has.then(|| Box::new(()) as Box<dyn std::any::Any>)
                .ok_or(std::io::ErrorKind::OutOfMemory.into())
        }));
        set_reader(worker.into_reader(told)).unwrap();
        assert_eq!(read_bytes(&step, ModelFormat::Step), model);
        assert_eq!(parts(b"no model"), Err(ModelError::Damaged));
        assert_eq!(calls.load(Ordering::Relaxed), 2);
        assert_eq!(failures.load(Ordering::Relaxed), 0);
        // It is not read here instead.
        assert_eq!(
            read_bytes(&step, ModelFormat::Step),
            Err(ModelError::Unknown)
        );
        assert_eq!(failures.load(Ordering::Relaxed), 1);
    }

    pub fn all() {
        let tests: [(&str, fn()); 6] = [
            ("pole", a_surface_pole_survives_both_worker_answers),
            ("answer", the_answer_is_the_one_of_this_process),
            ("end", a_stop_and_the_deadline_end_the_process),
            (
                "failure",
                a_process_that_fails_is_told_from_a_file_that_is_refused,
            ),
            ("limits", a_file_or_an_answer_over_a_limit_is_too_large),
            ("reader", a_worker_reads_for_all_loaders),
        ];
        for (name, test) in tests {
            test();
            println!("test {name} ... ok");
        }
    }
}

fn main() {
    #[cfg(all(feature = "step", not(target_arch = "wasm32")))]
    match std::env::args()
        .nth(1)
        .filter(|a| ["--serve", "--hang", "--noise", "--crash"].contains(&a.as_str()))
    {
        Some(how) => tests::work(&how).unwrap(),
        None => tests::all(),
    }
}

//! Reading STEP files in a process that can be stopped, for programs that open the files of others: a file
//! that takes minutes or all memory, or brings the reader down, does not take the program with it.
//!
//! [`Worker`] is the side of the program, and [`serve`] that of the process it starts. This is often the same
//! program with an argument of its own:
//!
//! ```no_run
//! use pcb_scene3d::step::{set_reader, worker};
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! if std::env::args().nth(1).as_deref() == Some("--read-step") {
//!     worker::serve(std::io::stdin().lock(), std::io::stdout().lock())?;
//!     return Ok(());
//! }
//! let worker = worker::Worker::new(std::env::current_exe()?, ["--read-step"]);
//! // Every STEP file is read there from now on.
//! set_reader(worker.into_reader(|why| eprintln!("{why}"))).map_err(|_| "there is a reader already")?;
//! # Ok(())
//! # }
//! ```

use std::any::Any;
use std::ffi::OsString;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use super::{Reader, StepPart, TOLERANCE_MM, list, read};
use crate::loaders::{LoadedModel, ModelError, is_iges};

/// The first bytes of a question, with the version of its form at the end.
const ASK: [u8; 8] = *b"PSLASKS\x01";
/// How often a stop and the deadline are looked at.
const LOOK: Duration = Duration::from_millis(20);

/// How much one file may take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Largest file, bytes. 128 MiB by default.
    pub input: u64,
    /// Largest answer, bytes: a triangle takes about 80. 256 MiB by default.
    pub output: u64,
    /// Longest time, the start of the process included. 45 s by default.
    pub time: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            input: 128 << 20,
            output: 256 << 20,
            time: Duration::from_secs(45),
        }
    }
}

/// Called with each process before it gets its file; what it gives is kept until the process has ended.
/// For what the system offers to hold a process down, such as a job object of Windows. On an error the
/// process is ended.
pub type OnSpawn = Arc<dyn Fn(&Child) -> io::Result<Box<dyn Any>> + Send + Sync>;

/// Reads each STEP file in a process of its own.
#[derive(Clone)]
pub struct Worker {
    /// The program to start.
    pub program: PathBuf,
    /// Its arguments, by which it knows that it is to call [`serve`].
    pub args: Vec<OsString>,
    /// What one file may take.
    pub limits: Limits,
    /// See [`OnSpawn`].
    pub on_spawn: Option<OnSpawn>,
}

impl std::fmt::Debug for Worker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Worker")
            .field("program", &self.program)
            .field("args", &self.args)
            .field("limits", &self.limits)
            .finish_non_exhaustive()
    }
}

/// Why a [`Worker`] gives nothing.
#[derive(Debug)]
#[non_exhaustive]
pub enum WorkerError {
    /// The file was refused. All others say nothing about it.
    Model(ModelError),
    /// The caller stopped it.
    Stopped,
    /// It took longer than [`Limits::time`].
    TimedOut,
    /// The process did not start, crashed, or gave no answer that can be read.
    Process(io::Error),
}

impl std::fmt::Display for WorkerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Model(why) => write!(f, "{why}"),
            Self::Stopped => f.write_str("reading the STEP file was stopped"),
            Self::TimedOut => f.write_str("reading the STEP file took too long"),
            Self::Process(why) => write!(f, "the process that reads STEP files failed: {why}"),
        }
    }
}

impl std::error::Error for WorkerError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Model(why) => Some(why),
            Self::Process(why) => Some(why),
            Self::Stopped | Self::TimedOut => None,
        }
    }
}

/// [`ModelError::Unknown`] for all that says nothing about the file.
impl From<WorkerError> for ModelError {
    fn from(why: WorkerError) -> Self {
        match why {
            WorkerError::Model(why) => why,
            WorkerError::Stopped | WorkerError::TimedOut | WorkerError::Process(_) => Self::Unknown,
        }
    }
}

/// What is wanted of a file.
#[derive(Debug, Clone, Copy)]
enum Question {
    /// The model, with a chord tolerance.
    Model(f64),
    Parts,
}

impl Worker {
    /// A worker with the usual [`Limits`].
    pub fn new(
        program: impl Into<PathBuf>,
        args: impl IntoIterator<Item = impl Into<OsString>>,
    ) -> Self {
        Self {
            program: program.into(),
            args: args.into_iter().map(Into::into).collect(),
            limits: Limits::default(),
            on_spawn: None,
        }
    }

    /// The model of a STEP file, as [`read()`] gives it. Set `stop` from another thread to end the process.
    ///
    /// # Errors
    ///
    /// Why there is no model.
    pub fn model(
        &self,
        bytes: &[u8],
        tolerance_mm: f64,
        stop: &AtomicBool,
    ) -> Result<LoadedModel, WorkerError> {
        let limit = self.limits.output;
        self.ask(Question::Model(tolerance_mm), bytes, stop, &|answer| {
            LoadedModel::read_answer(answer, limit)
        })
    }

    /// The parts of a STEP file, as [`parts()`](super::parts()) gives them.
    ///
    /// # Errors
    ///
    /// Why there are none.
    pub fn parts(&self, bytes: &[u8], stop: &AtomicBool) -> Result<Vec<StepPart>, WorkerError> {
        let limit = self.limits.output;
        self.ask(Question::Parts, bytes, stop, &|answer| {
            StepPart::read_answer(answer, limit)
        })
    }

    /// The reader that asks this worker, for [`set_reader`](super::set_reader). `failed` is told what goes wrong
    /// with the process, which the readers of models have no word for: they give [`ModelError::Unknown`] then.
    pub fn into_reader(self, failed: impl Fn(&WorkerError) + Send + Sync + 'static) -> Reader {
        let worker = Arc::new(self);
        let failed = Arc::new(move |why: WorkerError| {
            if !matches!(why, WorkerError::Model(_)) {
                failed(&why);
            }
            ModelError::from(why)
        });
        let (parts, parts_failed) = (Arc::clone(&worker), Arc::clone(&failed));
        Reader {
            model: Box::new(move |bytes, tolerance_mm| {
                let model = worker.model(bytes, tolerance_mm, &AtomicBool::new(false));
                model.map_err(|why| failed(why))
            }),
            parts: Box::new(move |bytes| {
                let parts = parts.parts(bytes, &AtomicBool::new(false));
                parts.map_err(|why| parts_failed(why))
            }),
        }
    }

    fn ask<T: Send>(
        &self,
        question: Question,
        bytes: &[u8],
        stop: &AtomicBool,
        read: &(dyn Fn(BufReader<ChildStdout>) -> io::Result<Result<T, ModelError>> + Sync),
    ) -> Result<T, WorkerError> {
        if stop.load(Ordering::Acquire) {
            return Err(WorkerError::Stopped);
        }
        let length = bytes.len() as u64;
        if length > self.limits.input {
            return Err(WorkerError::Model(ModelError::TooLarge("bytes")));
        }
        let head = Head {
            question,
            output: self.limits.output,
            length,
        };
        let deadline = Instant::now() + self.limits.time;
        let mut process = Process::start(self).map_err(WorkerError::Process)?;
        let (Some(input), Some(output)) = (process.child.stdin.take(), process.child.stdout.take())
        else {
            let what = "the process has no input and output";
            return Err(WorkerError::Process(io::Error::other(what)));
        };
        std::thread::scope(|scope| {
            let (done, answer) = channel();
            scope.spawn(move || {
                let answer = send(input, head, bytes).and_then(|()| read(BufReader::new(output)));
                // Nobody waits any more after a stop.
                drop(done.send(answer));
            });
            let answer = loop {
                match answer.recv_timeout(LOOK) {
                    Ok(answer) => break answer,
                    Err(RecvTimeoutError::Timeout) => {}
                    // The thread that reads has panicked, which its scope passes on.
                    Err(RecvTimeoutError::Disconnected) => {
                        break Err(io::ErrorKind::UnexpectedEof.into());
                    }
                }
                let why = if stop.load(Ordering::Acquire) {
                    WorkerError::Stopped
                } else if Instant::now() >= deadline {
                    WorkerError::TimedOut
                } else {
                    continue;
                };
                // That closes both pipes, on which the other thread may wait.
                process.end();
                return Err(why);
            };
            answer
                .map_err(|why| WorkerError::Process(process.failure(why)))?
                .map_err(WorkerError::Model)
        })
    }
}

/// A process that does not outlive this value.
struct Process {
    child: Child,
    /// What [`Worker::on_spawn`] gave, dropped after the process has ended.
    held: Option<Box<dyn Any>>,
}

impl Process {
    fn start(worker: &Worker) -> io::Result<Self> {
        let mut command = Command::new(&worker.program);
        command
            .args(&worker.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            /// No console window opens for a program that has none itself.
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let mut process = Self {
            child: command.spawn()?,
            held: None,
        };
        // It has not got its file yet.
        if let Some(on_spawn) = &worker.on_spawn {
            process.held = Some(on_spawn(&process.child)?);
        }
        Ok(process)
    }

    /// Ends it, unless it has ended.
    fn end(&mut self) {
        // It fails for a process that has just ended, which is as good.
        let _ = self.child.kill();
        // Without it an ended process keeps its number. What it ended with tells nothing now.
        let _ = self.child.wait();
    }

    /// The error of an answer that was not whole, with how the process ended when that is the reason.
    fn failure(&mut self, why: io::Error) -> io::Error {
        // It has closed its output, or soon will, so that it is about to end.
        let end = Instant::now() + Duration::from_secs(1);
        while Instant::now() < end {
            match self.child.try_wait() {
                Ok(Some(status)) if status.success() => return why,
                Ok(Some(status)) => return io::Error::other(status.to_string()),
                Ok(None) => std::thread::sleep(LOOK),
                Err(_) => return why,
            }
        }
        why
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        self.end();
    }
}

/// What stands before the file.
#[derive(Clone, Copy)]
struct Head {
    question: Question,
    /// The largest answer.
    output: u64,
    /// The bytes of the file.
    length: u64,
}

fn send(mut input: ChildStdin, head: Head, bytes: &[u8]) -> io::Result<()> {
    let (kind, tolerance) = match head.question {
        Question::Model(tolerance) => (0, tolerance),
        Question::Parts => (1, TOLERANCE_MM),
    };
    input.write_all(&ASK)?;
    input.write_all(&[kind])?;
    input.write_all(&tolerance.to_le_bytes())?;
    input.write_all(&head.output.to_le_bytes())?;
    input.write_all(&head.length.to_le_bytes())?;
    input.write_all(bytes)
}

fn receive(input: &mut impl Read) -> io::Result<Head> {
    let invalid = |what| io::Error::new(io::ErrorKind::InvalidData, what);
    let mut ask = [0; 8];
    input.read_exact(&mut ask)?;
    if ask != ASK {
        return Err(invalid("not a question of this version"));
    }
    let mut kind = [0; 1];
    input.read_exact(&mut kind)?;
    let mut number = || {
        let mut bytes = [0; 8];
        input.read_exact(&mut bytes).map(|()| bytes)
    };
    let tolerance = f64::from_le_bytes(number()?);
    let output = u64::from_le_bytes(number()?);
    let length = u64::from_le_bytes(number()?);
    let question = match kind {
        [0] => Question::Model(tolerance),
        [1] => Question::Parts,
        _ => return Err(invalid("not a question of this version")),
    };
    Ok(Head {
        question,
        output,
        length,
    })
}

/// Answers one question of a [`Worker`]: reads it from `input` and writes the answer to `output`, which are
/// standard input and output in the process that the worker starts. Print nothing else there. A file that is
/// refused is an answer too, and an IGES file is made a STEP file first, so that the process ends as after any other. The file is always read here,
/// whatever [`set_reader`](super::set_reader) was given.
///
/// # Errors
///
/// When `input` holds no question, or one of the two fails.
pub fn serve(mut input: impl Read, output: impl Write) -> io::Result<()> {
    let head = receive(&mut input)?;
    let mut bytes = Vec::new();
    input.take(head.length).read_to_end(&mut bytes)?;
    if (bytes.len() as u64) < head.length {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    let step = if is_iges(&bytes) {
        crate::iges::to_step(&bytes).map(|made| made.step.into_bytes())
    } else {
        Ok(bytes)
    };
    match head.question {
        Question::Model(tolerance_mm) => {
            let answer = step.and_then(|bytes| read(&bytes, tolerance_mm));
            reply(answer, head.output, output, |answer, mut to| {
                LoadedModel::write_answer(answer, &mut to)
            })
        }
        Question::Parts => reply(
            step.and_then(|bytes| list(&bytes)),
            head.output,
            output,
            |answer, mut to| StepPart::write_answer(answer, &mut to),
        ),
    }
}

/// Writes an answer, or that it would be too large.
fn reply<T, W: Write>(
    answer: Result<T, ModelError>,
    limit: u64,
    output: W,
    write: impl Fn(&Result<T, ModelError>, &mut dyn Write) -> io::Result<()>,
) -> io::Result<()> {
    let mut size = Counted(0);
    write(&answer, &mut size)?;
    let answer = if size.0 > limit {
        Err(ModelError::TooLarge("decoded size"))
    } else {
        answer
    };
    let mut output = BufWriter::new(output);
    write(&answer, &mut output)?;
    output.flush()
}

/// How many bytes were written.
struct Counted(u64);

impl Write for Counted {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 += bytes.len() as u64;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

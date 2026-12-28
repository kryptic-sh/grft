//! Running one command to completion, with a deadline.

use std::io::{
    Read,
    Write,
};
use std::process::{
    Command,
    Stdio,
};
use std::thread;
use std::time::{
    Duration,
    Instant,
};

/// How long one command may run before it is killed and the case errors: a
/// hang is a failure to report, not a reason to stall the suite.
pub const COMMAND_TIMEOUT: Duration = Duration::from_secs(60);

/// How often a running command is checked for having exited.
const POLL: Duration = Duration::from_millis(5);

/// What a command did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    /// The exit code, or `None` when a signal ended it.
    pub code: Option<i32>,
}

impl Output {
    /// The exit status as the oracle reports it.
    pub fn status_text(&self) -> String {
        self.code
            .map_or_else(|| "killed by a signal".to_owned(), |code| code.to_string())
    }
}

/// Run `command`, feeding it `stdin` (or nothing, closed), and collect what
/// it writes. Fails when it cannot start or runs past [`COMMAND_TIMEOUT`].
pub fn run(command: &mut Command, stdin: Option<&[u8]>) -> Result<Output, String> {
    run_with_timeout(command, stdin, COMMAND_TIMEOUT)
}

fn run_with_timeout(
    command: &mut Command,
    stdin: Option<&[u8]>,
    timeout: Duration,
) -> Result<Output, String> {
    let program = command.get_program().to_owned();
    let describe = || format!("{program:?}");
    let mut child = command
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{}: {e}", describe()))?;

    let writer = child.stdin.take().map(|mut pipe| {
        let input = stdin.unwrap_or_default().to_vec();
        // A command that exits without reading its input closes the pipe;
        // that is its business, and the comparison sees what it did.
        thread::spawn(move || drop(pipe.write_all(&input)))
    });
    let stdout = child.stdout.take().map(read_all);
    let stderr = child.stderr.take().map(read_all);

    let deadline = Instant::now() + timeout;
    let status = loop {
        if let Some(status) = child
            .try_wait()
            .map_err(|e| format!("{}: {e}", describe()))?
        {
            break status;
        }
        if Instant::now() >= deadline {
            child
                .kill()
                .map_err(|e| format!("{}: could not kill it: {e}", describe()))?;
            child.wait().map_err(|e| format!("{}: {e}", describe()))?;
            return Err(format!("{} ran past {timeout:?}", describe()));
        }
        thread::sleep(POLL);
    };

    loop {
        let done = writer.as_ref().is_none_or(thread::JoinHandle::is_finished)
            && stdout.as_ref().is_none_or(thread::JoinHandle::is_finished)
            && stderr.as_ref().is_none_or(thread::JoinHandle::is_finished);
        if done {
            break;
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "{}: pipes did not close within {timeout:?}",
                describe()
            ));
        }
        thread::sleep(POLL);
    }

    if let Some(writer) = writer {
        writer
            .join()
            .map_err(|_| format!("{}: the stdin writer panicked", describe()))?;
    }
    Ok(Output {
        stdout: join(stdout, "stdout")?,
        stderr: join(stderr, "stderr")?,
        code: status.code(),
    })
}

type Reader = thread::JoinHandle<std::io::Result<Vec<u8>>>;

fn read_all(mut pipe: impl Read + Send + 'static) -> Reader {
    thread::spawn(move || {
        let mut bytes = Vec::new();
        pipe.read_to_end(&mut bytes)?;
        Ok(bytes)
    })
}

fn join(reader: Option<Reader>, name: &str) -> Result<Vec<u8>, String> {
    let Some(reader) = reader else {
        return Ok(Vec::new());
    };
    reader
        .join()
        .map_err(|_| format!("the {name} reader panicked"))?
        .map_err(|e| format!("reading {name}: {e}"))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_grandchild_holding_pipes_open_times_out() {
        for script in ["sleep 2 &", "sleep 2 >/dev/null &", "sleep 2 2>/dev/null &"] {
            let mut command = Command::new("/bin/sh");
            command.args(["-c", script]);
            let start = Instant::now();
            let err = run_with_timeout(&mut command, None, Duration::from_millis(200)).unwrap_err();
            assert!(
                err.contains("pipes did not close"),
                "{script}: unexpected error: {err}"
            );
            assert!(
                start.elapsed() < Duration::from_secs(1),
                "{script}: timed out too slowly: {:?}",
                start.elapsed()
            );
        }
    }
}

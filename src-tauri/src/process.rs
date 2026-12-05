//! Every external process Stacks starts goes through here.
//!
//! Two things went wrong without it: a `git`/`gh` call could block forever (credential
//! prompt, unreachable remote) while holding the board's global write lock, and failures
//! arrived as untyped strings nobody could classify. Both are fixed at this boundary:
//! every command has a deadline, git is told never to prompt, and errors say which kind
//! of failure happened so callers can decide instead of matching substrings.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use wait_timeout::ChildExt;

/// Deadlines by intent. Anything that touches the network gets the long one; local
/// plumbing gets the short one so a wedged repository surfaces fast.
pub(crate) const LOCAL_TIMEOUT: Duration = Duration::from_secs(20);
pub(crate) const NETWORK_TIMEOUT: Duration = Duration::from_secs(120);
pub(crate) const LONG_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Debug, thiserror::Error)]
pub(crate) enum ProcessError {
    #[error("{program} could not be started: {source}")]
    Spawn {
        program: String,
        #[source]
        source: std::io::Error,
    },
    #[error("{program} {args} did not finish within {after:?}")]
    Timeout {
        program: String,
        args: String,
        after: Duration,
    },
    #[error("{program} {args} failed{}", .detail.as_ref().map(|value| format!(": {value}")).unwrap_or_default())]
    Failed {
        program: String,
        args: String,
        status: Option<i32>,
        detail: Option<String>,
    },
}

impl ProcessError {
    /// The failure was about time, not about the command. Retryable without a human.
    pub(crate) fn is_timeout(&self) -> bool {
        matches!(self, Self::Timeout { .. })
    }

    /// A retry can plausibly succeed (transient environment), as opposed to a command
    /// that returned a real error status.
    pub(crate) fn is_transient(&self) -> bool {
        matches!(self, Self::Timeout { .. } | Self::Spawn { .. })
    }
}

/// What a command printed. `status` is the exit code; success is decided by the caller,
/// because some callers ask yes/no questions with exit codes on purpose.
#[derive(Debug, Clone)]
pub(crate) struct ProcessOutput {
    pub(crate) status: Option<i32>,
    pub(crate) stdout: String,
    pub(crate) stderr: String,
}

impl ProcessOutput {
    pub(crate) fn success(&self) -> bool {
        self.status == Some(0)
    }
}

pub(crate) struct Runner {
    program: PathBuf,
    args: Vec<String>,

    deadline: Duration,
    environment: Vec<(String, String)>,
    stdin_text: Option<String>,
}

impl Runner {
    pub(crate) fn new(program: impl AsRef<Path>) -> Self {
        Self {
            program: program.as_ref().to_path_buf(),
            args: Vec::new(),
            deadline: LOCAL_TIMEOUT,
            environment: Vec::new(),
            stdin_text: None,
        }
    }

    /// `git -C <path> <args...>`: the shape almost every call site wants.
    pub(crate) fn git(repository: impl AsRef<Path>, args: &[&str]) -> Self {
        let runner = Self::new("git")
            .arg("-C")
            .arg(repository.as_ref().to_string_lossy().to_string())
            .args(args.iter().copied())
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_ASKPASS", "")
            .env("SSH_ASKPASS", "")
            .env("GIT_OPTIONAL_LOCKS", "0");
        runner
    }

    /// The deadline for network-touching commands (fetch, push, remote probes).
    pub(crate) fn network(mut self) -> Self {
        self.deadline = NETWORK_TIMEOUT;
        self
    }

    /// Uploads can be large; give a push room before deciding it hung.
    pub(crate) fn long(mut self) -> Self {
        self.deadline = LONG_TIMEOUT;
        self
    }

    #[cfg(test)]
    pub(crate) fn deadline(mut self, deadline: Duration) -> Self {
        self.deadline = deadline;
        self
    }

    pub(crate) fn arg(mut self, value: impl Into<String>) -> Self {
        self.args.push(value.into());
        self
    }

    pub(crate) fn args<I, S>(mut self, values: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.args.extend(values.into_iter().map(Into::into));
        self
    }

    pub(crate) fn env(mut self, key: &str, value: impl Into<String>) -> Self {
        self.environment.push((key.to_string(), value.into()));
        self
    }

    #[cfg(test)]
    pub(crate) fn stdin(mut self, text: impl Into<String>) -> Self {
        self.stdin_text = Some(text.into());
        self
    }

    fn describe(&self) -> (String, String) {
        (
            self.program.to_string_lossy().to_string(),
            self.args.join(" "),
        )
    }

    pub(crate) fn run(self) -> Result<ProcessOutput, ProcessError> {
        let (program, args) = self.describe();
        let mut command = Command::new(&self.program);
        command
            .args(&self.args)
            .stdin(if self.stdin_text.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (key, value) in &self.environment {
            command.env(key, value);
        }
        let started = Instant::now();
        let mut child = command.spawn().map_err(|source| ProcessError::Spawn {
            program: program.clone(),
            source,
        })?;
        if let Some(text) = self.stdin_text.clone() {
            if let Some(mut stdin) = child.stdin.take() {
                use std::io::Write;
                let _ = stdin.write_all(text.as_bytes());
            }
        }
        let status = match child.wait_timeout(self.deadline) {
            Ok(Some(status)) => status,
            Ok(None) => {
                // The deadline is the whole point: kill the tree, then report the wait.
                crate::degrade::incidental("kill a child process", child.kill());
                crate::degrade::incidental("wait for an exiting child", child.wait());
                tracing::warn!(%program, %args, deadline = ?self.deadline, "Process timed out and was killed");
                return Err(ProcessError::Timeout {
                    program,
                    args,
                    after: self.deadline,
                });
            }
            Err(source) => {
                crate::degrade::incidental("kill a child process", child.kill());
                crate::degrade::incidental("wait for an exiting child", child.wait());
                return Err(ProcessError::Spawn {
                    program,
                    source,
                });
            }
        };
        let mut stdout = String::new();
        let mut stderr = String::new();
        if let Some(mut pipe) = child.stdout.take() {
            crate::degrade::incidental("drain a command pipe", pipe.read_to_string(&mut stdout));
        }
        if let Some(mut pipe) = child.stderr.take() {
            crate::degrade::incidental("drain a command pipe", pipe.read_to_string(&mut stderr));
        }
        let output = ProcessOutput {
            status: status.code(),
            stdout,
            stderr,
        };
        tracing::debug!(
            %program,
            %args,
            status = ?output.status,
            elapsed_ms = started.elapsed().as_millis(),
            "Process finished"
        );
        Ok(output)
    }

    /// For callers that need a succeeding command: non-zero becomes
    /// [`ProcessError::Failed`] carrying stderr, so the message is the tool's own words.
    pub(crate) fn run_checked(self) -> Result<ProcessOutput, ProcessError> {
        let (program, args) = self.describe();
        let output = self.run()?;
        if !output.success() {
            let detail = output.stderr.trim().to_string();
            return Err(ProcessError::Failed {
                program,
                args,
                status: output.status,
                detail: (!detail.is_empty()).then_some(detail),
            });
        }
        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hung_process_is_killed_at_its_deadline() {
        let started = Instant::now();
        let error = Runner::new("/bin/sh")
            .args(["-c", "sleep 30"])
            .deadline(Duration::from_millis(150))
            .run()
            .unwrap_err();
        assert!(error.is_timeout(), "{error}");
        assert!(error.is_transient());
        assert!(started.elapsed() < Duration::from_secs(5), "the deadline was enforced");
    }

    #[test]
    fn a_failing_command_carries_the_tools_own_words() {
        let error = Runner::new("/bin/sh")
            .args(["-c", "echo 'no such remote' >&2; exit 3"])
            .run_checked()
            .unwrap_err();
        match &error {
            ProcessError::Failed { status, detail, .. } => {
                assert_eq!(*status, Some(3));
                assert_eq!(detail.as_deref(), Some("no such remote"));
            }
            other => panic!("unexpected: {other:?}"),
        }
        assert!(!error.is_transient());
    }

    #[test]
    fn stdin_is_delivered_and_stdout_is_captured() {
        let output = Runner::new("/bin/sh")
            .args(["-c", "cat"])
            .stdin("hello\n")
            .run_checked()
            .unwrap();
        assert_eq!(output.stdout, "hello\n");
    }

    #[test]
    fn git_never_prompts_for_credentials() {
        // The env is what stops a private remote from blocking on a terminal prompt.
        let runner = Runner::git("/tmp", &["status"]);
        let prompt = runner
            .environment
            .iter()
            .find(|(key, _)| key == "GIT_TERMINAL_PROMPT");
        assert_eq!(prompt.map(|(_, value)| value.as_str()), Some("0"));
    }

    #[test]
    fn a_missing_program_is_a_spawn_error() {
        let error = Runner::new("/nonexistent/stacks-test-binary")
            .run()
            .unwrap_err();
        assert!(matches!(error, ProcessError::Spawn { .. }));
    }
}

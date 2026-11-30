//! Present interactive signer output while omitting the routine ICP sign-only handoff.
use std::{
    io::{self, Write},
    process::{Command, ExitStatus},
    sync::atomic::AtomicBool,
    time::Duration,
};

pub(super) fn run(mut command: Command) -> io::Result<ExitStatus> {
    if super::VERBOSE_SIGNER
        .try_with(|verbose| *verbose)
        .unwrap_or(true)
    {
        return command.status();
    }
    quiet(command, &mut io::stderr())
}

fn quiet(mut command: Command, output: &mut impl Write) -> io::Result<ExitStatus> {
    let mut transcript = Transcript::default();
    // Signing may wait for a person. Only a partial prefix survives between chunks.
    let report = ic_host_process::run_foreground(
        command.env("NO_COLOR", "1"),
        usize::MAX,
        Duration::MAX,
        &AtomicBool::new(false),
        |bytes| transcript.forward(bytes, output),
    );
    if report.cleanup.is_empty() {
        if let (None, Some(status)) = (&report.failure, report.status) {
            output.write_all(&transcript.prefix)?;
            output.flush()?;
            return Ok(status);
        }
        if let Some(
            ic_host_process::Failure::Io(error)
            | ic_host_process::Failure::Observer { cause: error, .. },
        ) = report.failure
        {
            return Err(error);
        }
    }
    Err(io::Error::other(crate::process::CaptureFailure {
        report,
        stdout: Vec::new(),
        stderr: Vec::new(),
    }))
}

// Bound the lookahead to one known prefix. Prompts without newlines pass immediately.
#[derive(Default)]
struct Transcript {
    prefix: Vec<u8>,
    routine_line: usize,
    suppress: Option<bool>,
}

impl Transcript {
    fn forward(&mut self, bytes: &[u8], output: &mut impl Write) -> io::Result<()> {
        const ROUTINE: &[&[u8]] = &[
            b"Signed the update call to '",
            b"It can be submitted between ",
            b"Written to ",
            b"WARN no Candid interface was available, so the message carries none;",
        ];
        let mut visible = Vec::with_capacity(bytes.len());
        for &byte in bytes {
            match self.suppress {
                None => {
                    self.prefix.push(byte);
                    if self.prefix == ROUTINE[self.routine_line] {
                        self.suppress = Some(true);
                        self.prefix.clear();
                    } else if !ROUTINE[self.routine_line].starts_with(&self.prefix) {
                        self.suppress = Some(false);
                        visible.append(&mut self.prefix);
                    }
                }
                Some(false) => visible.push(byte),
                Some(true) => (),
            }
            if byte == b'\n' {
                self.routine_line = if self.suppress == Some(true) {
                    (self.routine_line + 1) % ROUTINE.len()
                } else {
                    0
                };
                self.suppress = None;
            }
        }
        output.write_all(&visible)?;
        output.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_chunks_forward_the_prompt_before_the_routine_lines() {
        let mut transcript = Transcript::default();
        let mut display = Vec::new();
        let prompt = b"Touch your signing device: ";
        transcript.forward(prompt, &mut display).unwrap();
        assert_eq!(display, prompt);
        for byte in b"\nSigned the update call to 'test'\nIt can be submitted between a and b\nWritten to attempt.json\nWARN no Candid interface was available, so the message carries none; ...\n" {
            transcript.forward(std::slice::from_ref(byte), &mut display).unwrap();
        }
        assert_eq!(display, [prompt.as_slice(), b"\n"].concat());
    }

    #[test]
    fn missing_signer_preserves_the_spawn_error() {
        let directory = tempfile::tempdir().unwrap();
        let command = Command::new(directory.path().join("missing-signer"));
        assert_eq!(
            quiet(command, &mut Vec::new()).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }

    #[test]
    fn failed_signer_keeps_its_diagnostic_and_exit_status() {
        let mut signer = Command::new("sh");
        signer.args([
            "-c",
            "printf 'signer stdout'; printf 'Written to recovery log\nkey unavailable\nSig' >&2; exit 23",
        ]);
        let stdout = tempfile::tempfile().unwrap();
        signer.stdout(stdout.try_clone().unwrap());
        let mut diagnostic = Vec::new();
        assert_eq!(quiet(signer, &mut diagnostic).unwrap().code(), Some(23));
        assert_eq!(diagnostic, b"Written to recovery log\nkey unavailable\nSig");
        use std::os::unix::fs::FileExt;
        let mut bytes = [0; 13];
        stdout.read_exact_at(&mut bytes, 0).unwrap();
        assert_eq!(&bytes, b"signer stdout");
    }
}

//! Present interactive signer output while omitting ICP 1.7's offline handoff.
use nix::pty::openpty;
use std::{
    fs::File,
    io::{self, IsTerminal, Read, Write},
    os::fd::OwnedFd,
    process::{Command, ExitStatus},
};

pub(super) fn run(mut command: Command) -> io::Result<ExitStatus> {
    if super::VERBOSE_SIGNER
        .try_with(|verbose| *verbose)
        .unwrap_or(true)
    {
        return command.status();
    }
    // Dialoguer checks whether stderr is a terminal, then disables echo and
    // reads the password on the inherited input terminal. Only output is relayed.
    quiet(command, io::stderr().is_terminal(), &mut io::stderr())
}

fn quiet(mut command: Command, terminal: bool, output: &mut impl Write) -> io::Result<ExitStatus> {
    let (mut reader, writer) = if terminal {
        let pair = openpty(None, None)?;
        // OwnedFd::try_clone sets close-on-exec. The signer only needs fd 2.
        (
            File::from(pair.master.try_clone()?),
            File::from(pair.slave.try_clone()?),
        )
    } else {
        let (read, write) = io::pipe()?;
        (
            File::from(OwnedFd::from(read)),
            File::from(OwnedFd::from(write)),
        )
    };
    let mut child = command.env("NO_COLOR", "1").stderr(writer).spawn()?;
    drop(command);
    let forwarded = forward(&mut reader, output, terminal);
    drop(reader);
    if let Err(error) = forwarded {
        // A disconnected display may have lost a password prompt.
        let _ = child.kill();
        child.wait()?;
        return Err(error);
    }
    child.wait()
}

// Bound the lookahead to one known prefix. Unrecognized output, including a
// password prompt without a newline, is forwarded immediately.
fn forward(reader: &mut impl Read, output: &mut impl Write, terminal: bool) -> io::Result<()> {
    const ROUTINE: &[&[u8]] = &[
        b"Signed the update call to '",
        b"It can be submitted between ",
        b"Written to ",
        b"WARN no Candid interface was available, so the message carries none;",
    ];
    let mut prefix = Vec::new();
    let mut routine_line = 0;
    let mut suppress = None;
    let mut buffer = [0; 4096];
    loop {
        let count = match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => count,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            // Linux signals the last slave closing with EIO; Darwin returns EOF.
            Err(e) if terminal && e.raw_os_error() == Some(nix::errno::Errno::EIO as i32) => break,
            Err(e) => return Err(e),
        };
        let mut visible = Vec::with_capacity(count);
        for &byte in &buffer[..count] {
            match suppress {
                None => {
                    prefix.push(byte);
                    if prefix == ROUTINE[routine_line] {
                        suppress = Some(true);
                        prefix.clear();
                    } else if !ROUTINE[routine_line].starts_with(&prefix) {
                        suppress = Some(false);
                        visible.append(&mut prefix);
                    }
                }
                Some(false) => visible.push(byte),
                Some(true) => (),
            }
            if byte == b'\n' {
                routine_line = if suppress == Some(true) {
                    (routine_line + 1) % ROUTINE.len()
                } else {
                    0
                };
                suppress = None;
            }
        }
        output.write_all(&visible)?;
        output.flush()?;
    }
    output.write_all(&prefix)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interactive_signer_gets_a_terminal_and_its_prompt_arrives_before_input() {
        let (answer, mut input) = io::pipe().unwrap();
        let mut signer = Command::new("bash");
        signer.stdin(answer).args(["-c", r#"
            test -t 2 || exit 10
            printf 'Touch your signing device: ' >&2
            read -r -t 5 reply && test "$reply" = confirmed || exit 11
            printf "\nSigned the update call to 'test'\nIt can be submitted between a and b\nWritten to attempt.json\nWARN no Candid interface was available, so the message carries none; ...\n" >&2
        "#]);
        let (mut progress, mut display) = io::pipe().unwrap();
        std::thread::scope(|scope| {
            let signer = scope.spawn(move || quiet(signer, true, &mut display).unwrap());
            let mut prompt = [0; b"Touch your signing device: ".len()];
            progress.read_exact(&mut prompt).unwrap();
            assert_eq!(&prompt, b"Touch your signing device: ");
            writeln!(input, "confirmed").unwrap();
            assert!(signer.join().unwrap().success());
            let mut remaining = String::new();
            progress.read_to_string(&mut remaining).unwrap();
            assert!(remaining.trim().is_empty(), "{remaining}");
        });
    }

    #[test]
    fn failed_signer_keeps_its_diagnostic_and_exit_status() {
        let mut signer = Command::new("sh");
        signer.args([
            "-c",
            "printf 'Written to recovery log\nkey unavailable' >&2; exit 23",
        ]);
        let mut diagnostic = Vec::new();
        assert_eq!(
            quiet(signer, false, &mut diagnostic).unwrap().code(),
            Some(23)
        );
        assert_eq!(diagnostic, b"Written to recovery log\nkey unavailable");
    }
}

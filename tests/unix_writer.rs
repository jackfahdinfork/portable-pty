#![cfg(unix)]

use portable_pty::{native_pty_system, CommandBuilder, PtySize};
use std::io::{ErrorKind, Read, Write};
use std::sync::mpsc;
use std::time::Duration;

#[test]
fn cancelling_input_preserves_blocking_output_resize_and_child_exit() {
    let pair = native_pty_system().openpty(PtySize::default()).unwrap();
    let mut reader = pair.master.try_clone_reader().unwrap();
    let (mut writer, stop) = pair.master.take_cancellable_writer().unwrap();
    assert!(pair.master.take_writer().is_err());
    assert!(pair.master.take_cancellable_writer().is_err());

    let mut cmd = CommandBuilder::new("/bin/sh");
    cmd.args(["-c", r#"read line && echo "received:$line" && stty size"#]);
    let mut child = pair.slave.spawn_command(cmd).unwrap();
    drop(pair.slave);
    let (tx, rx) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let mut output = String::new();
        tx.send(reader.read_to_string(&mut output).map(|_| output))
            .unwrap();
    });
    // The reader shares O_NONBLOCK with the writer, but must still wait for input.
    assert!(matches!(
        rx.recv_timeout(Duration::from_millis(50)),
        Err(mpsc::RecvTimeoutError::Timeout)
    ));
    pair.master
        .resize(PtySize {
            rows: 31,
            cols: 92,
            ..PtySize::default()
        })
        .unwrap();
    writer.write_all(b"ready\n").unwrap();
    writer.flush().unwrap();
    stop.cancel();
    stop.cancel();
    assert_eq!(
        writer.write(b"late").unwrap_err().kind(),
        ErrorKind::BrokenPipe
    );
    assert_eq!(writer.flush().unwrap_err().kind(), ErrorKind::BrokenPipe);
    drop(writer);
    let result = rx.recv_timeout(Duration::from_secs(5));
    if result.is_err() {
        let _ = child.kill();
    }
    let status = child.wait().unwrap();
    let output = result.unwrap().unwrap();
    worker.join().unwrap();
    assert!(status.success());
    assert!(output.lines().any(|line| line == "received:ready"));
    assert!(output.lines().any(|line| line == "31 92"));
}

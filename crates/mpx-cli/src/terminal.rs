//! Stops the program from the terminal: with the key Q, with Ctrl+C or when the terminal closes.

use std::io::{IsTerminal, stdin};
use std::thread;
use tokio::sync::oneshot;

/// Reads the keys of the terminal until this value is dropped.
pub struct Keys {
    quit: oneshot::Receiver<()>,
    #[cfg(unix)]
    _mode: unix::KeyMode,
}

impl Keys {
    /// `None` if there is no terminal that can supply keys.
    pub fn open() -> Option<Self> {
        if !stdin().is_terminal() {
            return None;
        }
        #[cfg(unix)]
        let mode = unix::KeyMode::new()?;
        let (sender, quit) = oneshot::channel();
        // The thread waits for a key until the program ends.
        thread::spawn(move || {
            if wait_for_quit().is_ok() {
                let _ = sender.send(());
            }
        });
        Some(Self {
            quit,
            #[cfg(unix)]
            _mode: mode,
        })
    }
}

/// Ends when the user stops the program.
pub async fn stop_signal(keys: Option<&mut Keys>) {
    let key = async {
        // Without keys, only the signals can stop the program.
        let pressed = match keys {
            Some(keys) => (&mut keys.quit).await.is_ok(),
            None => false,
        };
        if !pressed {
            std::future::pending::<()>().await;
        }
    };
    tokio::select! {
        () = key => {}
        () = system_signal() => {}
    }
}

#[cfg(unix)]
async fn system_signal() {
    use tokio::signal::unix::{SignalKind, signal};
    let wait = async |kind| match signal(kind) {
        Ok(mut signal) => {
            signal.recv().await;
        }
        // The signal then stops the program without this function.
        Err(_) => std::future::pending().await,
    };
    tokio::select! {
        () = wait(SignalKind::interrupt()) => {}
        () = wait(SignalKind::terminate()) => {}
        () = wait(SignalKind::hangup()) => {}
    }
}

#[cfg(windows)]
async fn system_signal() {
    if tokio::signal::ctrl_c().await.is_err() {
        std::future::pending::<()>().await;
    }
}

#[cfg(unix)]
fn wait_for_quit() -> std::io::Result<()> {
    use std::io::Read;
    let mut key = [0];
    loop {
        stdin().read_exact(&mut key)?;
        if key[0].eq_ignore_ascii_case(&b'q') {
            return Ok(());
        }
    }
}

#[cfg(windows)]
fn wait_for_quit() -> std::io::Result<()> {
    use crossterm::event::{Event, KeyCode, KeyEventKind, read};
    loop {
        if let Event::Key(key) = read()?
            && key.kind == KeyEventKind::Press
            && matches!(key.code, KeyCode::Char('q' | 'Q'))
        {
            return Ok(());
        }
    }
}

#[cfg(unix)]
mod unix {
    use rustix::process::getpgrp;
    use rustix::termios::{LocalModes, OptionalActions, Termios, tcgetattr, tcgetpgrp, tcsetattr};
    use std::io::stdin;

    /// The terminal supplies each key immediately, without the key Enter. The normal mode comes
    /// back when this value is dropped.
    pub struct KeyMode {
        normal: Termios,
    }

    impl KeyMode {
        /// `None` if the program operates in the background. The system stops a background
        /// program that changes the terminal.
        pub fn new() -> Option<Self> {
            if tcgetpgrp(stdin()).ok()? != getpgrp() {
                return None;
            }
            let normal = tcgetattr(stdin()).ok()?;
            let mut mode = normal.clone();
            mode.local_modes -= LocalModes::ICANON | LocalModes::ECHO;
            tcsetattr(stdin(), OptionalActions::Now, &mode).ok()?;
            Some(Self { normal })
        }
    }

    impl Drop for KeyMode {
        fn drop(&mut self) {
            let _ = tcsetattr(stdin(), OptionalActions::Now, &self.normal);
        }
    }
}

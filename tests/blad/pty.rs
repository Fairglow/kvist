use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::AsFd;
use std::path::Path;
use std::process::{Child, Command, Stdio};

use nix::poll::{PollFd, PollFlags, poll};
use nix::pty::{Winsize, openpty};
use unicode_width::UnicodeWidthChar;
use vte::{Params, Parser, Perform};

use super::Style;

pub(super) fn assert_dump_without_terminal(path: &Path) {
    let pty = openpty(None, None).expect("open output-only PTY");
    let home = path.parent().expect("fixture directory");
    let output = Command::new("/usr/bin/setsid")
        .args([
            "--wait",
            env!("CARGO_BIN_EXE_blad"),
            "--dump",
            "--color",
            "always",
            "--syntax",
            "text",
        ])
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::from(pty.slave))
        .env_clear()
        .env("TERM", "xterm-256color")
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home)
        .env("KVIST_SYSTEM_CONFIG_DIR", home)
        .env("XDG_CACHE_HOME", home)
        .output()
        .expect("run Blad without a controlling terminal");
    assert!(output.status.success(), "{:?}", output.stderr);
    let mut body = Vec::new();
    let mut master = File::from(pty.master);
    loop {
        let mut bytes = [0; 256];
        match master.read(&mut bytes) {
            Ok(0) => break,
            Ok(n) => body.extend_from_slice(&bytes[..n]),
            Err(error) if error.raw_os_error() == Some(nix::libc::EIO) => break,
            Err(error) => panic!("read Blad dump from PTY: {error}"),
        }
    }
    assert_eq!(
        String::from_utf8(body).unwrap().replace("\r\n", "\n"),
        "dump without a terminal session\n"
    );
}

pub(super) struct Viewer {
    child: Child,
    master: File,
    parser: Parser,
    screen: Screen,
}

impl Viewer {
    pub(super) fn start(path: &Path, syntax: &str, width: u16, height: u16) -> Self {
        let pty = openpty(
            Some(&Winsize {
                ws_row: height,
                ws_col: width,
                ws_xpixel: 0,
                ws_ypixel: 0,
            }),
            None,
        )
        .expect("open viewer PTY");
        let home = path.parent().expect("fixture directory");
        let child = Command::new("/usr/bin/setsid")
            .args(["--ctty", "--wait", env!("CARGO_BIN_EXE_blad")])
            .args(["--syntax", syntax])
            .arg(path)
            .env_clear()
            .env("TERM", "xterm-256color")
            .env("HOME", home)
            .env("XDG_CONFIG_HOME", home)
            .env("KVIST_SYSTEM_CONFIG_DIR", home)
            .env("XDG_CACHE_HOME", home)
            .current_dir(home)
            .stdin(Stdio::from(pty.slave.try_clone().expect("clone PTY stdin")))
            .stdout(Stdio::from(
                pty.slave.try_clone().expect("clone PTY stdout"),
            ))
            .stderr(Stdio::from(pty.slave))
            .spawn()
            .expect("start standalone Blad");
        Self {
            child,
            master: File::from(pty.master),
            parser: Parser::new(),
            screen: Screen {
                cells: vec![vec![' '; usize::from(width)]; usize::from(height)],
                styles: vec![vec![Style::default(); usize::from(width)]; usize::from(height)],
                style: Style::default(),
                x: 0,
                y: 0,
                frame_done: false,
            },
        }
    }

    pub(super) fn frame_after(&mut self, keys: &[u8]) -> Vec<String> {
        self.screen.frame_done = false;
        self.master.write_all(keys).expect("send viewer navigation");
        let deadline = super::common::Deadline::new(super::common::scaled_secs(5));
        while !self.screen.frame_done {
            let remaining = deadline.time_left();
            assert!(
                !remaining.is_zero(),
                "timeout class={}: timed out waiting for Blad's frame",
                super::common::TIMEOUT_CLASS
            );
            let mut fds = [PollFd::new(self.master.as_fd(), PollFlags::POLLIN)];
            let timeout = remaining.as_millis().clamp(1, 5000) as u16;
            if poll(&mut fds, timeout).expect("poll viewer PTY") != 0 {
                let mut bytes = [0; 4096];
                let size = self.master.read(&mut bytes).expect("read viewer PTY");
                assert_ne!(size, 0, "Blad exited before rendering a frame");
                self.parser.advance(&mut self.screen, &bytes[..size]);
            }
        }
        self.screen
            .cells
            .iter()
            .map(|row| row.iter().collect())
            .collect()
    }

    pub(super) fn style_at(&self, x: usize, y: usize) -> Style {
        self.screen.styles[y][x]
    }
}

impl Drop for Viewer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Screen {
    cells: Vec<Vec<char>>,
    styles: Vec<Vec<Style>>,
    style: Style,
    x: usize,
    y: usize,
    frame_done: bool,
}

impl Perform for Screen {
    fn print(&mut self, c: char) {
        if let Some(cell) = self.cells[self.y].get_mut(self.x) {
            *cell = c;
            self.styles[self.y][self.x] = self.style;
            self.x += c.width().unwrap_or(1);
        }
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            b'\r' => self.x = 0,
            b'\n' => self.y = (self.y + 1).min(self.cells.len() - 1),
            _ => {}
        }
    }

    fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], _: bool, action: char) {
        let param = |index| {
            params
                .iter()
                .nth(index)
                .map_or(0, |values| usize::from(values[0]))
        };
        match (intermediates, action) {
            (b"", 'H' | 'f') => {
                self.y = param(0).saturating_sub(1).min(self.cells.len() - 1);
                self.x = param(1).saturating_sub(1).min(self.cells[0].len() - 1);
            }
            (b"", 'J') if param(0) == 2 => {
                self.cells.iter_mut().for_each(|row| row.fill(' '));
                self.styles
                    .iter_mut()
                    .for_each(|row| row.fill(Style::default()));
            }
            (b"", 'm') if params.iter().next().is_none() => self.style = Style::default(),
            (b"", 'm') => self.style.apply_sgr_codes(params.iter().flatten().copied()),
            (b"?", 'l') if param(0) == 2026 => self.frame_done = true,
            _ => {}
        }
    }
}

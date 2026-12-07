//! PROTOTYPE (JRST-764): throwaway, not part of the app. Delete freely.
//!
//! Question: when a client attaches to a Host-owned Terminal, should the Host send
//! (a) a libghostty snapshot then the raw PTY byte stream (client runs its own emulator), or
//! (b) rendered cell rows + diffs that the client only draws?
//!
//! What it does:
//! 1. RECORD: runs real programs in a real PTY with a live "Host" emulator answering
//!    terminal queries, and records a tape of output chunks + resizes (laptop <-> phone width).
//! 2. REPLAY per attach point: a Host emulator H replays the tape; at the attach point a client C
//!    is built from H's binary snapshot (and C2 from a VT re-emit, the version-mismatch fallback).
//!    Both then get every later event (bytes and resizes, in order). After every event the
//!    viewport (text + colours + attrs + cursor) of C/C2 is compared with H; full Formatter dumps
//!    (incl. scrollback) are compared at checkpoints.
//! 3. BANDWIDTH: bytes on the wire after attach for (a) snapshot + raw bytes, and for (b) a
//!    reasonably compact row-diff encoding sent at most every 16 ms (and a 100 ms variant).
//!
//! Run: cargo run --release --example proto_jrst764_screen_transport [-- scenario...]
//! Scenarios: shell vim top claude flood (default: all). Output dir: $PROTO_OUT or ./target/proto_jrst764
use libghostty_vt::fmt::{Format, Formatter, FormatterOptions};
use libghostty_vt::render::{CellIterator, RowIterator};
use libghostty_vt::screen::CellWide;
use libghostty_vt::snapshot::Decoder;
use libghostty_vt::{RenderState, Terminal};
use portable_pty::{native_pty_system, CommandBuilder, PtySize};
use std::fmt::Write as _;
use std::io::{Read, Write};
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

const LAPTOP: (u16, u16) = (160, 45);
const PHONE: (u16, u16) = (56, 30);
const ENVELOPE: usize = 12; // per-message overhead we'd add (type, seq, len) — JRST-761

#[derive(Clone)]
enum Ev {
    Out(u64, Vec<u8>),
    Resize(u64, u16, u16),
}
impl Ev {
    fn t(&self) -> u64 {
        match self {
            Ev::Out(t, _) | Ev::Resize(t, ..) => *t,
        }
    }
}

enum Step {
    Wait(u64),
    Type(&'static str),
    Resize((u16, u16)),
}
use Step::*;

fn new_term(cols: u16, rows: u16) -> Terminal<'static, 'static> {
    let mut t: Terminal<'static, 'static> = Terminal::new(cols, rows).unwrap();
    setup(&mut t);
    t
}
fn setup(t: &mut Terminal<'_, '_>) {
    t.set_scrollback_max_lines(Some(10_000)).unwrap();
    t.set_scrollback_max_bytes(Some(64 * 1024 * 1024)).unwrap();
    let _ = t.set_continuation_max_bytes(64 * 1024);
}

// ---------------------------------------------------------------- record

fn record(steps: &[Step]) -> Vec<Ev> {
    let (mut cols, mut rows) = LAPTOP;
    let pair = native_pty_system()
        .openpty(PtySize { rows, cols, pixel_width: cols * 8, pixel_height: rows * 16 })
        .unwrap();
    let mut cmd = CommandBuilder::new("/bin/bash");
    cmd.args(["--noprofile", "--norc"]);
    cmd.env("TERM", "xterm-256color");
    cmd.env("PS1", "\\w $ ");
    cmd.env("BASH_SILENCE_DEPRECATION_WARNING", "1");
    cmd.cwd(std::env::current_dir().unwrap());
    let mut child = pair.slave.spawn_command(cmd).unwrap();
    drop(pair.slave);
    let mut reader = pair.master.try_clone_reader().unwrap();
    let mut writer = pair.master.take_writer().unwrap();
    let (otx, orx) = channel::<Vec<u8>>();
    std::thread::spawn(move || {
        let mut buf = [0u8; 16 * 1024];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 || otx.send(buf[..n].to_vec()).is_err() {
                break;
            }
        }
    });
    // The live Host emulator: answers queries (DA, cursor position, ...) like the real one would.
    let (wtx, wrx) = channel::<Vec<u8>>();
    let mut host = new_term(cols, rows);
    host.on_pty_write(move |_t, d| {
        let _ = wtx.send(d.to_vec());
    })
    .unwrap();

    let start = Instant::now();
    let ms = || start.elapsed().as_millis() as u64;
    let mut tape = vec![];
    let pump = |host: &mut Terminal, until: Instant, tape: &mut Vec<Ev>, writer: &mut Box<dyn Write + Send>| loop {
        let now = Instant::now();
        let left = until.saturating_duration_since(now);
        match orx.recv_timeout(left.max(Duration::from_millis(1))) {
            Ok(b) => {
                host.vt_write(&b);
                tape.push(Ev::Out(ms(), b));
                while let Ok(r) = wrx.try_recv() {
                    let _ = writer.write_all(&r);
                }
            }
            Err(_) => {}
        }
        if Instant::now() >= until {
            break;
        }
    };
    pump(&mut host, Instant::now() + Duration::from_millis(400), &mut tape, &mut writer);
    for s in steps {
        match s {
            Wait(n) => pump(&mut host, Instant::now() + Duration::from_millis(*n), &mut tape, &mut writer),
            Type(s) => {
                for chunk in s.as_bytes().chunks(1) {
                    writer.write_all(chunk).unwrap();
                    pump(&mut host, Instant::now() + Duration::from_millis(8), &mut tape, &mut writer);
                }
            }
            Resize((c, r)) => {
                (cols, rows) = (*c, *r);
                host.resize(cols, rows, 8, 16).unwrap();
                pair.master
                    .resize(PtySize { rows, cols, pixel_width: cols * 8, pixel_height: rows * 16 })
                    .unwrap();
                tape.push(Ev::Resize(ms(), cols, rows));
            }
        }
    }
    pump(&mut host, Instant::now() + Duration::from_millis(300), &mut tape, &mut writer);
    let _ = child.kill();
    tape
}

fn scenarios() -> Vec<(&'static str, Vec<Step>)> {
    vec![
        ("shell", vec![
            Type("ls -la /usr/bin | head -400\r"), Wait(600),
            Type("git log --oneline -n 300 --color=always | cat\r"), Wait(800),
            Type("printf '\\e[31mred \\e[1;32mbold green \\e[4;38;2;255;128;0mtruecolor ul\\e[0m \\e]8;;https://example.com\\e\\\\link\\e]8;;\\e\\\\ 漢字 🙂\\n'\r"), Wait(300),
            Resize(PHONE), Wait(500), Type("echo on-phone\r"), Wait(300),
            Resize(LAPTOP), Wait(500),
        ]),
        ("vim", vec![
            Type("vim -u NONE -N -c 'syntax on' -c 'set number' -c 'set hlsearch' src/terminal/engine.rs\r"), Wait(1200),
            Type("\x04"), Wait(200), Type("\x04"), Wait(200), Type("/Shared\r"), Wait(400),
            Resize(PHONE), Wait(700), Type("\x04"), Wait(300), Type("jjjjjjjjjj"), Wait(300),
            Resize(LAPTOP), Wait(700), Type("\x15"), Wait(300),
            Type(":q!\r"), Wait(500),
        ]),
        ("top", vec![
            Type("top -s 1 -n 25\r"), Wait(3500),
            Resize(PHONE), Wait(2500),
            Resize(LAPTOP), Wait(2000),
            Type("q"), Wait(400),
        ]),
        ("claude", vec![
            Type("claude\r"), Wait(7000),
            Type("hello from the prototype, do not send"), Wait(800),
            Resize(PHONE), Wait(2500),
            Resize(LAPTOP), Wait(2500),
            Type("\x03"), Wait(400), Type("\x03"), Wait(1500),
        ]),
        ("flood", vec![
            Type("seq 1 200000\r"), Wait(2500),
            Resize(PHONE), Wait(800),
            Type("seq 1 20000 | tr '\\n' ' '; echo\r"), Wait(1200),
            Resize(LAPTOP), Wait(800),
        ]),
    ]
}

// ---------------------------------------------------------------- views

/// Viewport rows as a compact wire encoding, used both to compare screens and to price option (b).
/// Row = u16 index + u16 text len + text (blanks as ' ', right-trimmed) + u16 nruns + 13 B per style run.
struct View {
    rs: RenderState<'static>,
    ri: RowIterator<'static>,
    ci: CellIterator<'static>,
}
impl View {
    fn new() -> Self {
        Self { rs: RenderState::new().unwrap(), ri: RowIterator::new().unwrap(), ci: CellIterator::new().unwrap() }
    }
    fn rows(&mut self, t: &Terminal<'static, '_>) -> (Vec<Vec<u8>>, Option<(u16, u16)>) {
        let snap = self.rs.update(t).unwrap();
        let cursor = if snap.cursor_visible().unwrap_or(false) {
            snap.cursor_viewport().ok().flatten().map(|c| (c.x, c.y))
        } else {
            None
        };
        let mut out = vec![];
        let mut iter = self.ri.update(&snap).unwrap();
        let mut text = String::new();
        let mut y = 0u16;
        while let Some(row) = iter.next() {
            let mut line = String::new();
            let mut runs: Vec<(u16, u16, [u8; 4], [u8; 4], u8)> = vec![];
            let mut cells = self.ci.update(row).unwrap();
            let mut col = 0u16;
            while let Some(cell) = cells.next() {
                let x = col;
                col += 1;
                let raw = cell.raw_cell().unwrap();
                let wide = raw.wide().unwrap_or(CellWide::Narrow);
                if matches!(wide, CellWide::SpacerTail | CellWide::SpacerHead) {
                    continue;
                }
                text.clear();
                let _ = cell.graphemes_utf8(&mut text);
                line.push_str(if text.is_empty() { " " } else { &text });
                let enc = |c: Option<libghostty_vt::style::RgbColor>| match c {
                    Some(c) => [1, c.r, c.g, c.b],
                    None => [0; 4],
                };
                let (fg, bg) = (enc(cell.fg_color().ok().flatten()), enc(cell.bg_color().ok().flatten()));
                let mut flags = 0u8;
                if raw.has_styling().unwrap_or(false) {
                    if let Ok(s) = cell.style() {
                        flags = (s.bold as u8)
                            | (s.italic as u8) << 1
                            | (s.faint as u8) << 2
                            | (s.strikethrough as u8) << 3
                            | (s.invisible as u8) << 4
                            | ((s.underline != libghostty_vt::style::Underline::None) as u8) << 5
                            | (s.inverse as u8) << 6;
                    }
                }
                let w = if wide == CellWide::Wide { 2 } else { 1 };
                match runs.last_mut() {
                    Some(r) if (r.2, r.3, r.4) == (fg, bg, flags) && r.0 + r.1 == x => r.1 += w,
                    _ => runs.push((x, w, fg, bg, flags)),
                }
            }
            runs.retain(|r| r.2 != [0; 4] || r.3 != [0; 4] || r.4 != 0);
            let line = line.trim_end();
            let mut b = Vec::with_capacity(6 + line.len() + runs.len() * 13);
            b.extend(y.to_le_bytes());
            b.extend((line.len() as u16).to_le_bytes());
            b.extend(line.as_bytes());
            b.extend((runs.len() as u16).to_le_bytes());
            for (x, w, fg, bg, fl) in runs {
                b.extend(x.to_le_bytes());
                b.extend(w.to_le_bytes());
                b.extend(fg);
                b.extend(bg);
                b.push(fl);
            }
            out.push(b);
            y += 1;
        }
        (out, cursor)
    }
}

fn row_text(r: &[u8]) -> String {
    let n = u16::from_le_bytes([r[2], r[3]]) as usize;
    String::from_utf8_lossy(&r[4..4 + n]).into_owned()
}

fn dump(t: &Terminal, f: Format) -> Vec<u8> {
    let mut o = FormatterOptions::new().with_format(f).with_unwrap(false).with_trim(false);
    if f == Format::Vt {
        o = o
            .with_palette(true)
            .with_modes(true)
            .with_scrolling_region(true)
            .with_tabstops(true)
            .with_pwd(true)
            .with_keyboard(true)
            .with_cursor(true)
            .with_style(true)
            .with_hyperlink(true)
            .with_protection(true)
            .with_kitty_keyboard(true)
            .with_charsets(true);
    }
    let mut fm = Formatter::new(t, o).unwrap();
    let n = fm.format_len().unwrap();
    let mut buf = vec![0u8; n];
    let n = fm.format_buf(&mut buf).unwrap();
    buf.truncate(n);
    buf
}

fn apply(t: &mut Terminal, e: &Ev) {
    match e {
        Ev::Out(_, b) => t.vt_write(b),
        Ev::Resize(_, c, r) => t.resize(*c, *r, 8, 16).unwrap(),
    }
}

// ---------------------------------------------------------------- replay

#[derive(Default)]
struct Fidelity {
    events: usize,
    view_mismatch: usize,
    first_bad: Option<String>,
    checkpoints: usize,
    plain_mismatch: usize,
    vt_mismatch: usize,
}

struct AttachResult {
    at: usize,
    label: String,
    size: (u16, u16),
    snap_bytes: usize,
    snap_enc_us: u128,
    snap_dec_us: u128,
    history_rows: u64,
    reemit_bytes: usize,
    snap: Fidelity,
    reemit: Fidelity,
    raw_after: usize,
    a16_msgs: usize,
    b16: usize,
    b100: usize,
    b_first: usize,
}

fn check(f: &mut Fidelity, ev: usize, h: &(Vec<Vec<u8>>, Option<(u16, u16)>), c: &(Vec<Vec<u8>>, Option<(u16, u16)>)) {
    f.events += 1;
    if h != c {
        f.view_mismatch += 1;
        if f.first_bad.is_none() {
            let mut s = format!("event {ev}: ");
            if h.0.len() != c.0.len() {
                let _ = write!(s, "rows {} vs {}", h.0.len(), c.0.len());
            } else if let Some(y) = (0..h.0.len()).find(|&y| h.0[y] != c.0[y]) {
                let (ht, ct) = (row_text(&h.0[y]), row_text(&c.0[y]));
                if ht == ct {
                    let _ = write!(s, "row {y} same text, style differs: {ht:.60?}");
                } else {
                    let _ = write!(s, "row {y}\n      host  : {ht:.100?}\n      client: {ct:.100?}");
                }
            } else {
                let _ = write!(s, "cursor {:?} vs {:?}", h.1, c.1);
            }
            f.first_bad = Some(s);
        }
    }
}

fn checkpoint(f: &mut Fidelity, h: &Terminal<'static, 'static>, c: &Terminal<'static, 'static>) {
    f.checkpoints += 1;
    let (hp, cp) = (dump(h, Format::Plain), dump(c, Format::Plain));
    if hp != cp {
        f.plain_mismatch += 1;
        if std::env::var("PROTO_DIAG").is_ok() {
            let (hl, cl): (Vec<_>, Vec<_>) = (hp.split(|b| *b == b'\n').collect(), cp.split(|b| *b == b'\n').collect());
            let i = (0..hl.len().min(cl.len())).find(|&i| hl[i] != cl[i]);
            eprintln!(
                "  plain dump: host {} lines / client {} lines; first diff line {:?}: host {:?} client {:?}",
                hl.len(), cl.len(), i,
                i.map(|i| String::from_utf8_lossy(&hl[i][..hl[i].len().min(40)]).into_owned()),
                i.map(|i| String::from_utf8_lossy(&cl[i][..cl[i].len().min(40)]).into_owned()),
            );
        }
    }
    if dump(h, Format::Vt) != dump(c, Format::Vt) {
        f.vt_mismatch += 1;
    }
}

fn replay(tape: &[Ev], at: usize, label: String, out_dir: &std::path::Path, name: &str, keep: bool) -> AttachResult {
    let mut h = new_term(LAPTOP.0, LAPTOP.1);
    for e in &tape[..at] {
        apply(&mut h, e);
    }
    let size = (h.cols().unwrap(), h.rows().unwrap());
    // (a) binary snapshot
    let t0 = Instant::now();
    let mut snap = vec![];
    h.encode_snapshot(&mut snap).unwrap();
    let snap_enc_us = t0.elapsed().as_micros();
    let t0 = Instant::now();
    let dec = Decoder::new_buf(&snap).unwrap();
    let history_rows = dec.history_rows_primary().unwrap_or(0);
    let mut c: Terminal<'static, 'static> = dec.decode().unwrap();
    let snap_dec_us = t0.elapsed().as_micros();
    if std::env::var("PROTO_NO_SETUP").is_err() { setup(&mut c); }
    // fallback: VT re-emit into a fresh emulator
    let re = dump(&h, Format::Vt);
    let mut c2 = new_term(size.0, size.1);
    c2.vt_write(&re);

    let (mut vh, mut vc, mut vc2) = (View::new(), View::new(), View::new());
    let mut r = AttachResult {
        at, label, size, snap_bytes: snap.len(), snap_enc_us, snap_dec_us, history_rows,
        reemit_bytes: re.len(), snap: Fidelity::default(), reemit: Fidelity::default(),
        raw_after: 0, a16_msgs: 0, b16: 0, b100: 0, b_first: 0,
    };
    let hv = vh.rows(&h);
    check(&mut r.snap, at, &hv, &vc.rows(&c));
    check(&mut r.reemit, at, &hv, &vc2.rows(&c2));
    checkpoint(&mut r.snap, &h, &c);
    checkpoint(&mut r.reemit, &h, &c2);
    // (b) pricing: full frame now, then diffs per bucket
    let full: usize = hv.0.iter().map(Vec::len).sum::<usize>() + 6;
    r.b_first = full;
    let (mut sent16, mut sent100) = (hv.clone(), hv.clone());
    let (mut b16, mut b100) = (full, full);
    let mut bucket16 = tape.get(at).map(|e| e.t() / 16);
    let mut bucket100 = tape.get(at).map(|e| e.t() / 100);
    let mut a16 = 0usize;
    let mut last_a16 = None;
    let diff = |sent: &mut (Vec<Vec<u8>>, Option<(u16, u16)>), now: &(Vec<Vec<u8>>, Option<(u16, u16)>)| -> usize {
        let mut n = 0;
        if sent.0.len() != now.0.len() {
            n += now.0.iter().map(Vec::len).sum::<usize>() + 4;
        } else {
            for (a, b) in sent.0.iter().zip(&now.0) {
                if a != b {
                    n += b.len();
                }
            }
        }
        if n > 0 || sent.1 != now.1 {
            n += 6 + ENVELOPE;
        }
        *sent = now.clone();
        n
    };
    for (i, e) in tape.iter().enumerate().skip(at) {
        if let Ev::Out(_, b) = e {
            r.raw_after += b.len();
            if last_a16 != Some(e.t() / 16) {
                a16 += 1;
                last_a16 = Some(e.t() / 16);
            }
        }
        let b16k = e.t() / 16;
        if bucket16.is_some_and(|k| k != b16k) {
            b16 += diff(&mut sent16, &vh.rows(&h));
            bucket16 = Some(b16k);
        }
        let b100k = e.t() / 100;
        if bucket100.is_some_and(|k| k != b100k) {
            b100 += diff(&mut sent100, &vh.rows(&h));
            bucket100 = Some(b100k);
        }
        apply(&mut h, e);
        apply(&mut c, e);
        apply(&mut c2, e);
        let hv = vh.rows(&h);
        check(&mut r.snap, i, &hv, &vc.rows(&c));
        check(&mut r.reemit, i, &hv, &vc2.rows(&c2));
        if matches!(e, Ev::Resize(..)) || i + 1 == tape.len() {
            checkpoint(&mut r.snap, &h, &c);
            checkpoint(&mut r.reemit, &h, &c2);
        }
    }
    b16 += diff(&mut sent16, &vh.rows(&h));
    b100 += diff(&mut sent100, &vh.rows(&h));
    r.b16 = b16;
    r.b100 = b100;
    r.a16_msgs = a16;
    if keep {
        let screen = |t: &Terminal<'static, 'static>, v: &mut View| v.rows(t).0.iter().map(|r| row_text(r)).collect::<Vec<_>>().join("\n");
        let _ = std::fs::write(out_dir.join(format!("{name}_end_host.txt")), screen(&h, &mut vh));
        let _ = std::fs::write(out_dir.join(format!("{name}_end_client_snapshot.txt")), screen(&c, &mut vc));
        let _ = std::fs::write(out_dir.join(format!("{name}_end_client_reemit.txt")), screen(&c2, &mut vc2));
    }
    r
}

/// Screen at phone width right after the first PHONE resize, client attached before it.
fn phone_view(tape: &[Ev], out_dir: &std::path::Path, name: &str) {
    let Some(ri) = tape.iter().position(|e| matches!(e, Ev::Resize(_, c, _) if *c == PHONE.0)) else { return };
    let mut h = new_term(LAPTOP.0, LAPTOP.1);
    for e in &tape[..ri] {
        apply(&mut h, e);
    }
    let mut snap = vec![];
    h.encode_snapshot(&mut snap).unwrap();
    let mut c: Terminal<'static, 'static> = Decoder::new_buf(&snap).unwrap().decode().unwrap();
    if std::env::var("PROTO_NO_SETUP").is_err() { setup(&mut c); }
    // everything up to the next resize: the phone's view while it holds the size
    let end = tape[ri + 1..].iter().position(|e| matches!(e, Ev::Resize(..))).map_or(tape.len(), |p| ri + 1 + p);
    for e in &tape[ri..end] {
        apply(&mut h, e);
        apply(&mut c, e);
    }
    let (mut vh, mut vc) = (View::new(), View::new());
    let s = |t: &Terminal<'static, 'static>, v: &mut View| v.rows(t).0.iter().map(|r| format!("|{:<56}|", row_text(r))).collect::<Vec<_>>().join("\n");
    let txt = format!("HOST at phone width\n{}\n\nCLIENT (snapshot taken at laptop width, then resize in-stream)\n{}\n", s(&h, &mut vh), s(&c, &mut vc));
    let _ = std::fs::write(out_dir.join(format!("{name}_phone_view.txt")), txt);
}

fn kb(n: usize) -> String {
    if n >= 1 << 20 { format!("{:.1} MB", n as f64 / 1048576.0) } else { format!("{:.1} KB", n as f64 / 1024.0) }
}

fn main() {
    let out_dir = std::path::PathBuf::from(std::env::var("PROTO_OUT").unwrap_or("target/proto_jrst764".into()));
    std::fs::create_dir_all(&out_dir).unwrap();
    let want: Vec<String> = std::env::args().skip(1).collect();
    let mut report = String::from("# JRST-764 screen transport prototype\n\n");
    for (name, steps) in scenarios() {
        if !want.is_empty() && !want.iter().any(|w| w == name) {
            continue;
        }
        eprintln!("recording {name} ...");
        let tape = record(&steps);
        let raw: usize = tape.iter().map(|e| if let Ev::Out(_, b) = e { b.len() } else { 0 }).sum();
        let dur = tape.last().map_or(0, Ev::t);
        let _ = writeln!(report, "## {name}  ({} events, {} raw output over {:.1}s)\n", tape.len(), kb(raw), dur as f64 / 1000.0);
        let mut points: Vec<(usize, String)> = [10, 30, 50, 70, 90].iter().map(|p| (tape.len() * p / 100, format!("{p}%"))).collect();
        for (i, e) in tape.iter().enumerate() {
            if let Ev::Resize(_, c, r) = e {
                points.push((i, format!("just before resize→{c}x{r}")));
                points.push((i + 1, format!("just after resize→{c}x{r}")));
            }
        }
        points.sort_by_key(|p| p.0);
        points.dedup_by_key(|p| p.0);
        let _ = writeln!(report, "| attach | size | snapshot | enc/dec µs | hist rows | re-emit | (a) snap: view bad / dumps bad | re-emit: view bad / dumps bad | (a) wire after attach | (b) 16ms | (b) 100ms |");
        let _ = writeln!(report, "|---|---|---|---|---|---|---|---|---|---|---|");
        let mut firsts = vec![];
        let n = points.len();
        for (k, (at, label)) in points.into_iter().enumerate() {
            let r = replay(&tape, at, label, &out_dir, name, k + 1 == n);
            let a_wire = r.snap_bytes + r.raw_after + r.a16_msgs * ENVELOPE;
            let _ = writeln!(
                report,
                "| {} (ev {}) | {}x{} | {} | {}/{} | {} | {} | {}/{} · {}/{}/{} | {}/{} · {}/{}/{} | {} | {} | {} |",
                r.label, r.at, r.size.0, r.size.1, kb(r.snap_bytes), r.snap_enc_us, r.snap_dec_us, r.history_rows,
                kb(r.reemit_bytes),
                r.snap.view_mismatch, r.snap.events, r.snap.plain_mismatch, r.snap.vt_mismatch, r.snap.checkpoints,
                r.reemit.view_mismatch, r.reemit.events, r.reemit.plain_mismatch, r.reemit.vt_mismatch, r.reemit.checkpoints,
                kb(a_wire), kb(r.b16), kb(r.b100),
            );
            if let Some(b) = r.snap.first_bad {
                firsts.push(format!("- snapshot @ {}: {b}", r.label));
            }
            if let Some(b) = r.reemit.first_bad {
                firsts.push(format!("- re-emit @ {}: {b}", r.label));
            }
        }
        if !firsts.is_empty() {
            let _ = writeln!(report, "\nFirst divergence per attach:\n{}", firsts.join("\n"));
        }
        report.push('\n');
        phone_view(&tape, &out_dir, name);
        eprint!("{report}");
        report.clear();
        report.push('\n');
    }
}

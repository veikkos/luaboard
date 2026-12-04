//! Remote touch (TOUCH, KEY) and the frame buffer only when it changed (FB <crc>).

use std::io::Read;
use std::time::{Duration, Instant};

use super::ota;
use crate::harness::{Ppm, T};

const EV_LUA: &str = r#"ev = {}
for _, k in ipairs({ "press", "long", "tap", "hold", "swipe" }) do
  touch.on(k, function(a, b, c)
    ev[#ev + 1] = k .. ":" .. tostring(a) .. (b and "," .. b or "") .. (c and "," .. c or "")
  end)
end
function evs() local s = table.concat(ev, " ") ev = {} return s end
function loop() disp.clear(0) end
"#;

/// Ask for the frame, read nothing for 200 ms, then read it: (the pixel
/// bytes that came, the bytes the reply said would come).
fn slow_frame(t: &T) -> (usize, usize) {
    let mut link = ota::open(t);
    let mut got = Vec::new();
    let _ = luaboard::write_all_reading(&mut *link, b"FB\n", Duration::from_secs(5), &mut |b| got.extend_from_slice(b));
    std::thread::sleep(Duration::from_millis(200));
    let mut buf = [0u8; 8192];
    let mut quiet = Instant::now();
    let (mut start, mut want) = (None, 0);
    while quiet.elapsed() < Duration::from_secs(3) {
        if let Ok(n) = link.read(&mut buf) {
            if n > 0 {
                got.extend_from_slice(&buf[..n]);
                quiet = Instant::now();
            }
        }
        if start.is_none() {
            let text = String::from_utf8_lossy(&got).into_owned();
            if let Some(at) = text.find("OK 320 240 rgb565 ") {
                if let Some(nl) = text[at..].find('\n') {
                    want = text[at..at + nl].split(' ').nth(4).and_then(|n| n.parse().ok()).unwrap_or(0);
                    start = Some(at + nl + 1);
                }
            }
        }
        if start.is_some_and(|s| got.len() - s >= want) {
            break;
        }
    }
    (start.map_or(0, |s| got.len() - s), want)
}

fn first_line(s: &str) -> &str {
    s.lines().next().unwrap_or("")
}

pub fn run(t: &mut T) {
    t.say("== remote touch (TOUCH, KEY, FB <crc>)");
    t.wipe();
    t.boot();

    t.write("ev.lua", EV_LUA);
    t.e(&["put", &t.path("ev.lua"), "--app", "ev", "--run", "ev.lua"]);

    // (--hold 0: the default 100 ms is held in real time, and a CLI a busy
    // computer leaves waiting for 800 ms turns it into a hold)
    t.e(&["touch", "50", "60", "--hold", "0"]);
    t.advance(100);
    let v = t.eval("evs()");
    t.check(v == "tap:50,60", "touch X Y taps the screen", |_| format!("remote tap: {v}"));
    t.e(&["touch", "B", "--hold", "0"]);
    t.advance(100);
    let v = t.eval("evs()");
    t.check(v == "press:B", "touch B presses the B button", |_| format!("remote B: {v}"));
    let r = t.raw(&["TOUCH 160 180", "TOUCH 160 140", "TOUCH 160 100", "TOUCH UP"]);
    t.advance(200);
    let v = t.eval("evs()");
    t.check(v == "swipe:up,160,180", "a swipe that arrives in one go is still a swipe", |_| {
        format!("batched swipe: {r} / {v}")
    });
    t.raw(&["TOUCH 30 40", "TOUCH UP"]);
    t.advance(200);
    let v = t.eval("evs()");
    t.check(v == "tap:30,40", "a tap whose down and up arrive together is still a tap", |_| {
        format!("batched tap: {v}")
    });
    t.raw(&["TOUCH 100 100"]);
    t.advance(1500);
    let r = t.eval("evs(), touch.read()");
    t.check(r == "hold:100,100\tnil", "a remote finger nobody repeats is let go after 1 s", |_| {
        format!("stuck finger: {r}")
    });
    let r = t.raw(&[
        "TOUCH 320 0",
        "TOUCH -1 5",
        "TOUCH 5",
        "TOUCH 1 2 3",
        "TOUCH 10x 5",
        "TOUCH UP 1",
        "KEY X",
        "KEY POWER 1",
    ]);
    let n = r.lines().filter(|l| l.starts_with("ERR usage")).count();
    t.check(n == 8, "bad TOUCH / KEY arguments are refused", |_| format!("bad args: {r}"));
    t.raw(&["TOUCH 0 279", "TOUCH UP"]);
    t.advance(200);
    let v = t.eval("evs()");
    t.check(v == "press:A", "the strip's corner is in the touch area", |_| format!("corner: {v}"));

    let fb = t.raw(&["FB 00000000"]);
    t.check(first_line(&fb).starts_with("OK 320 240 rgb565 153600 "), "FB <other crc>: the frame", |_| {
        format!("FB other crc: {}", first_line(&fb))
    });
    let crc = first_line(&fb).split_whitespace().nth(5).unwrap_or("").to_string();
    let r = t.raw(&[&format!("FB {crc}")]);
    t.check(first_line(&r) == "OK SAME", "FB <crc>: unchanged frame isn't sent again", |t| {
        format!("FB same: {}", t.raw(&[&format!("FB {crc}")]))
    });
    // The CLI's screenshot (a plain FB) shows what is on the LCD.
    let cli = t.path("cli.ppm");
    let out = t.e(&["screenshot", &cli]);
    let lcd = t.shot("lcd.ppm");
    let same = Ppm::load(std::path::Path::new(&cli)).same_as(&lcd);
    t.check(out.contains("(320x240)") && same, "luaboard screenshot: the frame as the LCD shows it", |_| {
        format!("screenshot: {out}, same as the LCD: {same}")
    });
    // A computer slow to read (a busy one) still gets the whole frame: while
    // it has the port open the device waits for it, as for a real computer
    // whose USB driver takes the bytes whatever its program is doing.
    let (got, want) = slow_frame(t);
    t.check(got >= want && want > 0, "a slow reader gets the whole frame", |_| format!("{got} of {want} bytes"));

    t.e(&["touch", "power"]);
    t.advance(300);
    let info = t.e(&["info"]);
    t.check(info.contains("running: -"), "touch power: the power key goes home", |_| {
        let l: Vec<&str> = info.lines().filter(|l| l.contains("running")).collect();
        format!("power key: {}", l.join("\n"))
    });

    // Over Wi-Fi: the same, but only for a paired, logged-in client.
    t.e(&["wifi", "set", "Home Net", "pw"]);
    let wport = t.wifi_port(); // the port the simulator's Wi-Fi server took
    let w = format!("tcp://127.0.0.1:{wport}");
    let wi = |t: &T, args: &[&str]| {
        let mut all = vec!["-p", &w, "--linger", "0"];
        all.extend_from_slice(args);
        t.cli(&all)
    };
    t.wifi_up();
    if !t.until_sim(3.0, |t| wi(t, &["ping"]).contains("not paired")) {
        t.bad("no Wi-Fi link");
    }
    let ok = wi(t, &["touch", "10", "10"]).contains("not paired");
    t.check(ok, "not paired: no remote touch over Wi-Fi", |t| {
        format!("unpaired touch: {}", wi(t, &["touch", "10", "10"]))
    });
    t.e(&["pair"]);
    t.e(&["put", &t.path("ev.lua"), "--app", "ev", "--run", "ev.lua"]);
    wi(t, &["touch", "70", "80", "--hold", "0"]);
    t.advance(100);
    let v = t.eval("evs()");
    t.check(v == "tap:70,80", "a paired computer touches over Wi-Fi", |_| format!("Wi-Fi tap: {v}"));
    t.stop();
}

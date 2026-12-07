//! The RTC chip keeps the time over a reset, and with a battery while the
//! board is off. Without one (the SE) a power-on means the chip had none
//! either: the real one then still holds the time it stopped at, its VL flag
//! clear, so it isn't asked.

use crate::harness::{E2E_TIME, T};

/// The device's time in UTC seconds, or 0 if it has none.
fn secs(t: &mut T) -> i64 {
    let out = t.eval("sys.time() or 0");
    out.lines().last().unwrap_or("").trim().parse().unwrap_or(0)
}

pub fn run(t: &mut T) {
    t.say("== RTC chip keeps the time over a reset");
    t.wipe();
    t.boot();
    t.e(&["wifi", "set", "Home Net", "pw"]);
    t.wait_lua(3.0, "sys.time() ~= nil");
    // the main loop writes the chip after the sync
    t.until(2.0, |t| t.work.join("nvs.bin.rtc").metadata().is_ok_and(|m| m.len() > 0));

    // A reset (a crash) with the network gone: only the chip knows the time.
    t.crash();
    t.boot_with(&["--set", "wifi=0"]);
    let s = secs(t);
    // The world starts at E2E_TIME again and the chip was set from it during
    // the first boot: not earlier than that, and not wildly later. (How much
    // later depends on how long the first boot ran, so no tighter bound.)
    // The chip counts whole seconds: a time set in the last moments of one
    // reads a second behind.
    let ok = s >= E2E_TIME as i64 - 1 && s < E2E_TIME as i64 + 3600;
    let time = t.e(&["time"]);
    t.check(ok && time.contains("RTC chip"), "time from the RTC chip after a reset, without Wi-Fi", |t| {
        format!("rtc: {s}, {}", t.e(&["time"]))
    });

    // Turned off (unplugged) and on again, without a battery: the chip isn't asked.
    t.stop();
    t.boot_with(&["--set", "wifi=0"]);
    let v = t.eval("sys.time()");
    t.check(v == "nil", "no battery: the RTC isn't trusted after a power-on", |t| format!("{v} / {}", t.e(&["time"])));

    // With a battery the chip kept counting while the board was off.
    t.stop();
    t.boot_with(&["--set", "wifi=0", "--set", "battery=80"]);
    let s = secs(t);
    let ok = s >= E2E_TIME as i64 - 1 && s < E2E_TIME as i64 + 3600;
    t.check(ok, "with a battery: time from the RTC chip after a power-on", |t| format!("rtc: {s}, {}", t.e(&["time"])));

    t.crash();
    t.boot_with(&["--set", "wifi=0", "--set", "battery=80", "--set", "rtc=lost"]); // the chip lost power: its time isn't trusted
    let v = t.eval("sys.time()");
    t.check(v == "nil", "RTC that lost power is ignored", |t| format!("lost RTC used: {}", t.eval("sys.time()")));
    let v = t.e(&["time", "--sync"]);
    t.check(v.contains("no network"), "time --sync without Wi-Fi says so", |_| "sync without network".into());
    t.crash();
}

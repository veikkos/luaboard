//! Updates on auto: before the Turn off after setting turns the device off,
//! it installs the app updates it knows about (a fake marketplace, over
//! HTTPS, trusted through SIM_CA_FILE), then turns off. Not with too little
//! battery, not on check, not over someone who touches it meanwhile; a
//! failure still ends with the device off, and the next off tries again.
//!
//! The device runs on USB power between the offs (the setting doesn't act
//! there) and is unplugged to let it turn off.

use super::market::{self, app_json, checks, flash};
use crate::fakes::marketplace::FakeMarket;
use crate::harness::{ui, T};

pub fn main_v(n: u32) -> String {
    format!("N = {n}\nfunction loop() end\n")
}

pub fn publish(market: &FakeMarket, version: &str, n: u32) {
    let json = app_json("hello", version);
    market.add("hello", "Hello", version, 1, &[("app.json", json.as_bytes()), ("main.lua", main_v(n).as_bytes())], &[]);
}

/// Where the device's log is now, in bytes; `since` reads it from there (as
/// bytes: a mark inside a character, or one made while a line was half
/// written, still works).
pub fn mark(t: &T) -> usize {
    std::fs::read(t.work.join("sim.err")).map(|b| b.len()).unwrap_or(0)
}

pub fn since(t: &T, from: usize) -> String {
    let bytes = std::fs::read(t.work.join("sim.err")).unwrap_or_default();
    String::from_utf8_lossy(&bytes[from.min(bytes.len())..]).into_owned()
}

/// The firmware's download from `m` on is over: installed, or failed. It
/// comes from a server on this computer, in real time, and the device gives
/// up on one that sends nothing for 15 s of its clock: waited for in real
/// time, as `until` would run that clock at 20 times real time, and a busy
/// computer can keep a server from sending for longer than 15 s / 20.
pub fn downloaded(t: &T, m: usize) -> bool {
    t.until_real(60.0, |t| {
        let log = since(t, m);
        log.contains("update: installed") || log.contains("update: install failed")
    })
}

/// The parts, one after the other, in `text`.
pub fn in_order(text: &str, parts: &[&str]) -> bool {
    let mut at = 0;
    for p in parts {
        match text[at..].find(p) {
            Some(i) => at += i + p.len(),
            None => return false,
        }
    }
    true
}

/// The device's last lines about this (for failure messages).
pub fn said(text: &str) -> String {
    let keep = |l: &&str| [" auto: ", " apps: ", " power: ", " update: "].iter().any(|k| l.contains(k));
    let lines: Vec<&str> = text.lines().filter(keep).collect();
    lines[lines.len().saturating_sub(5)..].join(" / ")
}

/// Settings > Updates tapped `taps` times (off -> check -> auto), then home
/// (the power key: a CoreS3 has no B).
pub fn updates_row(t: &mut T, taps: usize) -> String {
    t.tap_at(60, ui::SETTINGS);
    for _ in 0..taps {
        t.tap_at(60, ui::row(6));
    }
    t.ctl(&["power=short", "advance=300"]); // home
    t.info("updates")
}

/// A minute and more with no touch, on USB power; then unplugged, the
/// setting turns the device off: what the device said meanwhile, and
/// whether it is off.
pub fn unplug(t: &mut T) -> (String, bool) {
    t.advance(61_000);
    let m = mark(t);
    t.ctl(&["usb=0", "advance=1500"]);
    let ok = t.until(10.0, |t| since(t, m).contains("off wake=none by=setting"));
    let off = ok && t.wait_off();
    (since(t, m), off)
}

/// USB plugged in turns the board on; Wi-Fi joins and the marketplace check
/// a minute later is over.
pub fn plug_in(t: &mut T) -> bool {
    t.ctl(&["usb=1"]);
    let on = t.until(3.0, |t| t.eval("sys.info().boot") == "power");
    let n = checks(t);
    on && t.wifi_up() && {
        t.advance(65_000);
        t.until(5.0, |t| checks(t) > n)
    }
}

pub fn run(t: &mut T) {
    t.say("== Updates on auto: app updates before Turn off after turns the device off");
    let market = market::start(t);
    publish(&market, "1.0.1", 101);
    t.wipe();
    let url = market.url();
    t.boot_with(&[
        "--model",
        "cores3",
        "--set",
        "usb=1",
        "--set",
        "battery=80",
        "--set",
        &format!("update_every={}", market::DAY),
        "--set",
        &format!("apps_url={url}"),
    ]);
    market::install(t, "hello", &app_json("hello", "1.0.0"), &main_v(100));
    t.tap_at(60, ui::SETTINGS);
    t.tap_at(60, ui::row(3)); // Turn off after: never -> 1 min
    t.ctl(&["power=short", "advance=300"]); // home
    let mode = updates_row(t, 1); // check -> auto
    let checked = market::first_check(t);
    let n = t.info("app_updates");
    t.check(mode == "auto" && checked && n == "1", "auto, and the update is known", |_| {
        format!("updates: {mode}, checked {checked}, app_updates: {n}")
    });

    t.e(&["run", "hello"]);
    let (log, off) = unplug(t);
    let order = ["auto: start fw=- apps=1", "apps: install hello: ok", "power: off wake=none by=setting"];
    let ok = in_order(&log, &order) && off && flash(t, "hello/main.lua") == main_v(101).into_bytes();
    t.check(ok, "the app update is installed, then the device turns off", |_| format!("off {off}: {}", said(&log)));
    let on = plug_in(t);
    let ok = on && t.info("running") == "hello/main.lua" && t.info("app_updates") == "0";
    t.check(ok, "turned on: the app comes back, up to date", |t| {
        format!("on {on}, running {}, app_updates {}", t.info("running"), t.info("app_updates"))
    });

    t.say("   not with too little battery, not on check");
    publish(&market, "1.0.2", 102);
    market::next_check(t);
    t.ctl(&["battery=29"]);
    let (log, off) = unplug(t);
    let ok = log.contains("auto: skip battery") && !log.contains("auto: start") && off;
    let ok = ok && flash(t, "hello/main.lua") == main_v(101).into_bytes();
    t.check(ok, "29% battery: it says so and turns off without installing", |_| format!("off {off}: {}", said(&log)));
    t.ctl(&["battery=80"]);
    plug_in(t);

    t.ctl(&["power=short", "advance=300"]); // home
    let mode = updates_row(t, 2); // auto -> off -> check
    let n = checks(t);
    t.advance(65_000);
    let checked = t.until(5.0, |t| checks(t) > n) && t.info("app_updates") == "1";
    let (log, off) = unplug(t);
    let ok = mode == "check" && checked && !log.contains("auto: ") && off;
    t.check(ok, "on check: off without a word about installing", |_| {
        format!("updates: {mode}, checked {checked}, off {off}: {}", said(&log))
    });

    t.say("   a touch while it installs keeps the device on");
    plug_in(t);
    let mode = updates_row(t, 1); // check -> auto
    t.e(&["run", "hello"]);
    t.advance(61_000);
    // (the install's first request held: no answer the fast-forward should
    // wait for comes while it doesn't)
    market.hold("hello/app.json");
    t.server_silent(true);
    let m = mark(t);
    t.ctl(&["usb=0"]);
    let held = t.until(10.0, |_| market.log.has("HOLD hello/app.json"));
    t.tap_at(160, 120);
    market.release("hello/app.json");
    t.server_silent(false);
    let done = t.until(10.0, |t| since(t, m).contains("apps: install hello: ok"));
    t.advance(3_000);
    let log = since(t, m);
    let ok = mode == "auto" && held && done && !log.contains("off wake") && t.is("on");
    let ok = ok && t.info("running") == "hello/main.lua" && flash(t, "hello/main.lua") == main_v(102).into_bytes();
    t.check(ok, "installed, and the app runs again instead of the device turning off", |t| {
        format!("held {held}, done {done}, on {}, running {}: {}", t.is("on"), t.info("running"), said(&log))
    });
    t.ctl(&["usb=1"]);

    t.say("   a failure still turns it off; the next off tries again");
    publish(&market, "1.0.3", 103);
    market.corrupt("hello/main.lua");
    market::next_check(t);
    let (log, off) = unplug(t);
    let ok = in_order(&log, &["auto: failed", "power: off wake=none by=setting"]) && off;
    let ok = ok && flash(t, "hello/main.lua") == main_v(102).into_bytes();
    t.check(ok, "the install fails: the app stays as it was, the device turns off", |_| {
        format!("off {off}: {}", said(&log))
    });
    market.heal("hello/main.lua");
    let on = plug_in(t);
    let (log, off) = unplug(t);
    let ok = on && in_order(&log, &order) && off && flash(t, "hello/main.lua") == main_v(103).into_bytes();
    t.check(ok, "the next off installs it", |_| format!("on {on}, off {off}: {}", said(&log)));

    t.say("   USB plugged in while it installs keeps the device on, as a touch does");
    publish(&market, "1.0.4", 104);
    let on = plug_in(t);
    t.advance(61_000);
    market.hold("hello/app.json");
    t.server_silent(true);
    let holds = |m: &FakeMarket| m.log.lines().iter().filter(|l| *l == "HOLD hello/app.json").count();
    let before = holds(&market);
    let m = mark(t);
    t.ctl(&["usb=0"]);
    let held = t.until(10.0, |_| holds(&market) > before);
    t.ctl(&["usb=1"]);
    market.release("hello/app.json");
    t.server_silent(false);
    let done = t.until(10.0, |t| since(t, m).contains("apps: install hello: ok"));
    t.advance(3_000);
    let log = since(t, m);
    let ok = on && held && done && !log.contains("off wake") && t.info("screen") == "on";
    let ok = ok && t.info("running") == "hello/main.lua" && flash(t, "hello/main.lua") == main_v(104).into_bytes();
    t.check(ok, "installed, and the app runs again: Turn off after doesn't act on USB power", |t| {
        format!("held {held}, done {done}, screen {}, running {}: {}", t.info("screen"), t.info("running"), said(&log))
    });
    t.stop();
}

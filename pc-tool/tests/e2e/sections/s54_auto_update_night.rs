//! Updates on auto at night, for a board that stays on (here on USB power,
//! where Turn off after doesn't act): from 03:00 plus the minute it picked
//! (--set night_pick=0) until 05:00, with no touch for 30 minutes, it
//! installs the app updates and the firmware, as before an off, but nothing
//! turns off: the app comes back. An app's sys.keep_on doesn't hold it off.
//! Once a night.

use std::fs;

use super::market::{self, app_json, flash};
use super::ota::with_version;
use super::s52_auto_update::{downloaded, in_order, mark, said, since, updates_row};
use super::update::bin_url;
use crate::fakes::marketplace::FakeMarket;
use crate::fakes::releases::{manifest, FakeReleases, MANIFEST, UPDATE_BIN};
use crate::fakes::tls;
use crate::harness::{E2E_TIME, EXE, T};

const FROM: &str = "v0.0.1";
const RELEASE: &str = "v9.0.0";
/// 02:40 in the board's time zone (Finland, UTC+2 in November) the night
/// after E2E_TIME (13:30 UTC).
const NIGHT: u64 = E2E_TIME + 11 * 3600 + 10 * 60;

/// hello's main.lua, version n: it keeps the device on.
fn main_k(n: u32) -> String {
    format!("N = {n}\nsys.keep_on(true)\nfunction loop() end\n")
}

fn publish(market: &FakeMarket, version: &str, n: u32) {
    let json = app_json("hello", version);
    market.add("hello", "Hello", version, 1, &[("app.json", json.as_bytes()), ("main.lua", main_k(n).as_bytes())], &[]);
}

/// The device's clock a minute at a time (at most `minutes`) until it
/// starts installing: whether it did.
fn until_start(t: &mut T, from: usize, minutes: u32) -> bool {
    for _ in 0..minutes {
        if since(t, from).contains("auto: start") {
            return true;
        }
        t.advance(60_000);
    }
    since(t, from).contains("auto: start")
}

pub fn run(t: &mut T) {
    t.say("== Updates on auto at night, for a board on USB power");
    let cert = tls::self_signed();
    let market = FakeMarket::start(&cert);
    let rel = FakeReleases::start(&cert);
    let ca = t.write("ca.pem", &cert.pem);
    t.sim_env = vec![("SIM_CA_FILE".into(), ca)];
    // The simulator says it is FROM, here and in every image served (a
    // build's own version may be no version: ota::with_version).
    let base = t.work.join(format!("from-sim{EXE}"));
    with_version(t, FROM, &base);
    t.sim_bin = base;
    let img = fs::read(&t.sim_bin).unwrap();
    rel.set_file(UPDATE_BIN, img.clone());
    rel.set_manifest(&manifest(RELEASE, &bin_url(&rel, RELEASE), &img, 2, 1));
    publish(&market, "1.0.1", 101);

    t.wipe();
    let sets = [
        format!("time={NIGHT}"),
        format!("fw_version={FROM}"),
        format!("update_every={}", market::DAY),
        format!("apps_url={}", market.url()),
        format!("update_url=https://127.0.0.1:{}/latest/download/{MANIFEST}", rel.port),
        "night_pick=0".into(),
        "usb=1".into(),
    ];
    let mut args = vec!["--model", "cores3"];
    for s in &sets {
        args.extend(["--set", s.as_str()]);
    }
    t.boot_with(&args);
    market::install(t, "hello", &app_json("hello", "1.0.0"), &main_k(100));
    let mode = updates_row(t, 1); // check -> auto
    t.e(&["wifi", "set", "Home Net", "pw"]);
    let up = t.wifi_up();
    t.advance(65_000);
    let found = up && t.until(5.0, |t| t.info("update") == RELEASE && t.info("app_updates") == "1");
    t.e(&["run", "hello"]);
    let kept = t.eval("tostring(sys.keep_on())") == "true";
    t.check(mode == "auto" && found && kept, "auto, the release and the app update known, the app keeps it on", |t| {
        format!("updates {mode}, update {}, app_updates {}, kept on {kept}", t.info("update"), t.info("app_updates"))
    });

    t.say("   an edit not saved yet: the app updates, not the firmware (its restart would drop it)");
    // An installed app (not from the marketplace) with an upload in RAM
    // only: modified.
    t.write("scratch/main.lua", "function loop() end\n");
    t.e(&["install", &t.path("scratch")]);
    t.write("edit.lua", "-- not saved\n");
    t.e(&["put", &t.path("edit.lua"), "--app", "scratch"]);
    let modified =
        |t: &T| t.e(&["apps"]).lines().any(|l| l.starts_with("scratch") && l.contains("newer uploads in RAM"));
    t.check(modified(t), "scratch has an unsaved edit", |t| t.e(&["apps"]));
    // 02:41 now: the window opens at 03:00, and the last touch must be 30
    // minutes old.
    let m = mark(t);
    let started = until_start(t, m, 45);
    let done = started && t.until(10.0, |t| since(t, m).contains("apps: install hello: ok"));
    let back = done && t.until(10.0, |t| t.info("running") == "hello/main.lua");
    let log = since(t, m);
    let ok = back && in_order(&log, &["auto: night", "auto: start fw=- apps=1", "apps: install hello: ok"]);
    let ok = ok && t.info("slot") == "ota_0" && modified(t);
    t.check(ok, "the app update only, and the edit is still there", |t| {
        format!(
            "started {started}, done {done}, slot {}, running {}: {}",
            t.info("slot"),
            t.info("running"),
            said(&log)
        )
    });

    // A crash: the edit is gone, and it's 02:40 again, a new night.
    publish(&market, "1.0.2", 102);
    t.crash();
    t.boot_with(&args);
    let up = t.wifi_up();
    t.advance(65_000);
    let found = up && t.until(5.0, |t| t.info("update") == RELEASE && t.info("app_updates") == "1");
    t.check(found && !modified(t), "after a crash: the edit is gone, the updates known", |t| {
        format!("update {}, app_updates {}", t.info("update"), t.info("app_updates"))
    });
    t.e(&["run", "hello"]);
    let m = mark(t);
    let started = until_start(t, m, 45);
    let rebooted = started && downloaded(t, m) && since(t, m).contains("update: installed");
    let back = rebooted && t.until(10.0, |t| t.info("slot") == "ota_1" && t.info("running") == "hello/main.lua");
    let log = since(t, m);
    let start = format!("auto: start fw={RELEASE} apps=1");
    let order = ["auto: night", start.as_str(), "apps: install hello: ok", "update: installed"];
    let ok = back && in_order(&log, &order) && !log.contains("off wake") && !log.contains("off after update");
    let ok = ok && t.is("on") && flash(t, "hello/main.lua") == main_k(102).into_bytes();
    t.check(ok, "at night: the app update and the firmware, then the app again, on", |t| {
        format!(
            "started {started}, rebooted {rebooted}, slot {}, running {}: {}",
            t.info("slot"),
            t.info("running"),
            said(&log)
        )
    });

    t.say("   app updates alone: the app starts again; once a night");
    rel.set_manifest(&manifest(FROM, &bin_url(&rel, FROM), &img, 2, 1)); // the version it runs: nothing newer
    publish(&market, "1.0.3", 103);
    let m = mark(t);
    let started = until_start(t, m, 45);
    let done = started && t.until(10.0, |t| since(t, m).contains("apps: install hello: ok"));
    let back = done && t.until(10.0, |t| t.info("running") == "hello/main.lua");
    let log = since(t, m);
    let ok = back && in_order(&log, &["auto: night", "auto: start fw=- apps=1", "apps: install hello: ok"]);
    let ok = ok && t.is("on") && t.info("slot") == "ota_1" && flash(t, "hello/main.lua") == main_k(103).into_bytes();
    t.check(ok, "the app update, and the app runs again, no restart", |t| {
        format!("started {started}, done {done}, running {}: {}", t.info("running"), said(&log))
    });

    publish(&market, "1.0.4", 104);
    let m = mark(t);
    let again = until_start(t, m, 60);
    let known = t.info("app_updates") == "1";
    t.check(known && !again, "an hour on, still in the window: not twice a night", |t| {
        format!("app_updates {}, started again {again}: {}", t.info("app_updates"), said(&since(t, m)))
    });
    t.stop();
}

//! Updates on auto when the firmware goes wrong: a download that fails
//! while someone is there leaves no app to start at some later boot, and a
//! release that crashes and is rolled back isn't installed again (nor said
//! to be installed).

use std::fs;

use super::market::{self, app_json};
use super::ota::{failing, with_version};
use super::s52_auto_update::{downloaded, main_v, mark, said, since, unplug, updates_row};
use super::s53_auto_update_fw::checked;
use super::update::bin_url;
use crate::fakes::marketplace::FakeMarket;
use crate::fakes::releases::{manifest, FakeReleases, MANIFEST, UPDATE_BIN};
use crate::fakes::tls;
use crate::harness::{ui, EXE, RESTART_NOTICE_S, T};

const FROM: &str = "v0.0.1";
const RELEASE: &str = "v9.0.0";
const BAD: &str = "v9.5.0";

pub fn run(t: &mut T) {
    t.say("== Updates on auto when the firmware goes wrong");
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

    t.wipe();
    let sets = [
        format!("fw_version={FROM}"),
        format!("update_every={}", market::DAY),
        format!("apps_url={}", market.url()),
        format!("update_url=https://127.0.0.1:{}/latest/download/{MANIFEST}", rel.port),
        "usb=1".into(),
        "battery=80".into(),
    ];
    let mut args = vec!["--model", "cores3"];
    for s in &sets {
        args.extend(["--set", s.as_str()]);
    }
    t.boot_with(&args);
    market::install(t, "hello", &app_json("hello", "1.0.0"), &main_v(100));
    t.tap_at(60, ui::SETTINGS);
    t.tap_at(60, ui::row(3)); // Turn off after: never -> 1 min
    t.ctl(&["power=short", "advance=300"]); // home
    let mode = updates_row(t, 1); // check -> auto
    t.e(&["wifi", "set", "Home Net", "pw"]);
    let found = checked(t, RELEASE);
    t.check(mode == "auto" && found, "auto, and the release known", |t| {
        format!("updates {mode}, update {}", t.info("update"))
    });

    t.say("   a download that fails while someone is there");
    t.e(&["run", "hello"]);
    // The manifest's SHA-256 is another image's: the whole download comes,
    // then fails its check.
    let mut other = img.clone();
    other[1000] ^= 1;
    rel.set_manifest(&manifest(RELEASE, &bin_url(&rel, RELEASE), &other, 2, 1));
    t.advance(market::DAY);
    t.until(5.0, |t| t.info("update") == RELEASE);
    t.advance(61_000);
    let m = mark(t);
    rel.pause(UPDATE_BIN, 100_000); // the touch comes while it downloads, not after it failed
    t.ctl(&["usb=0", "advance=1500"]);
    let started = t.until(10.0, |t| since(t, m).contains("auto: start fw="));
    t.tap_at(160, 120);
    rel.resume();
    let failed = started && downloaded(t, m) && t.until(10.0, |t| since(t, m).contains("auto: failed"));
    let back = failed && t.until(10.0, |t| t.info("running") == "hello/main.lua") && t.is("on");
    t.check(back, "the firmware fails: the device stays on, in the app", |t| {
        format!("started {started}, failed {failed}, running {}: {}", t.info("running"), said(&since(t, m)))
    });
    t.ctl(&["usb=1"]);
    t.crash();
    t.boot_with(&args);
    let running = t.info("running");
    t.check(running == "-", "a later boot (a crash) doesn't start the app for an off that never came", |_| {
        format!("running {running}")
    });

    t.say("   a release that crashes and is rolled back");
    let bad = t.work.join(format!("bad-sim{EXE}"));
    failing(t, "init", &bad); // crashes before it confirms itself: the bootloader goes back
    let bad_img = fs::read(&bad).unwrap();
    rel.set_file(UPDATE_BIN, bad_img.clone());
    rel.set_manifest(&manifest(BAD, &bin_url(&rel, BAD), &bad_img, 2, 1));
    let found = checked(t, BAD);
    t.advance(61_000);
    let m = mark(t);
    t.ctl(&["usb=0", "advance=1500"]);
    // The new firmware crashes in its first boot, the one that was to go
    // straight back off: the old firmware's boot after the rollback is an
    // ordinary one, which says so (and stays on).
    let back = downloaded(t, m) && t.until(60.0, |t| t.info("ota") == "rolledback");
    // The toast comes after the Restarted screen (a crash reset).
    t.ctl(&["usb=1", &format!("advance={}", RESTART_NOTICE_S * 1000 + 500)]);
    let said_so = back && since(t, m).contains("toast the update kept crashing");
    let log = since(t, m);
    let after = log.split("was rolled back").nth(1).unwrap_or("");
    let ok = found && log.contains(&format!("auto: start fw={BAD}")) && said_so;
    let ok = ok && !after.contains("toast updated: firmware") && t.info("running") == "-" && t.is("on");
    t.check(ok, "it is installed, crashes, and the old firmware comes back saying so, not \"updated\"", |t| {
        format!("found {found}, back {back}, said so {said_so}, running {}: {}", t.info("running"), said(&log))
    });
    let again = checked(t, BAD);
    let (log, off) = unplug(t);
    let ok = again && !log.contains("auto: start") && off;
    t.check(ok, "the rolled-back release is still offered but not installed again", |_| {
        format!("offered {again}, off {off}: {}", said(&log))
    });
    t.stop();
}

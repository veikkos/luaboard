//! Updates on auto, firmware: before Turn off after turns the device off it
//! installs the app updates, then the newer release (a copy of the
//! simulator, from a fake release server), and the boot into it goes
//! straight back off. Not when USB powers that boot, or someone touched the
//! device meanwhile; never a release that won't run an installed app. The
//! next boot into the menu says what was installed.

use std::fs;

use super::market::{self, app_json, checks};
use super::ota::with_version;
use super::s52_auto_update::{downloaded, in_order, main_v, mark, plug_in, publish, said, since, unplug, updates_row};
use super::update::bin_url;
use crate::fakes::marketplace::FakeMarket;
use crate::fakes::releases::{manifest, FakeReleases, MANIFEST, UPDATE_BIN};
use crate::fakes::tls;
use crate::harness::{ui, EXE, T};

/// The version the device runs at first. The update is a copy of the
/// simulator, which runs its own build's version from then on: older than
/// RELEASE either way, so RELEASE is offered again after each update.
const FROM: &str = "v0.0.1";
const RELEASE: &str = "v9.0.0";

/// On USB power, the firmware release and an app update known: then
/// unplugged, the setting's off installs both and the boot after goes off.
/// What the device said from the unplugging on, and whether it is off.
pub fn unplug_fw(t: &mut T) -> (String, bool) {
    t.advance(61_000);
    let m = mark(t);
    t.ctl(&["usb=0", "advance=1500"]);
    let ok = downloaded(t, m) && t.until(10.0, |t| since(t, m).contains("auto: off after update"));
    let off = ok && t.wait_off();
    (since(t, m), off)
}

/// Unplugged until the auto update starts, then `meanwhile` while the
/// firmware downloads (it's paused for it: the download and the reboot
/// could otherwise be over before we saw it start); true once the device
/// has booted the new firmware and is on, running `app`.
fn interrupted(t: &mut T, rel: &FakeReleases, meanwhile: &[&str], app: &str) -> (String, bool) {
    t.advance(61_000);
    let m = mark(t);
    rel.pause(UPDATE_BIN, 100_000);
    t.ctl(&["usb=0", "advance=1500"]);
    let started = t.until(10.0, |t| since(t, m).contains("auto: start fw="));
    t.ctl(meanwhile);
    rel.resume();
    let installed = started && downloaded(t, m) && since(t, m).contains("update: installed");
    let back = installed && t.until(10.0, |t| t.info("running") == app);
    (since(t, m), back && t.is("on"))
}

/// Wi-Fi up after a boot, and the checks a minute later are over (both).
pub fn checked(t: &mut T, update: &str) -> bool {
    t.wifi_up() && {
        t.advance(65_000);
        t.until(5.0, |t| t.info("update") == update)
    }
}

pub fn run(t: &mut T) {
    t.say("== Updates on auto: the firmware too, and the boot after it goes back off");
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
    let good = manifest(RELEASE, &bin_url(&rel, RELEASE), &img, 2, 1);
    rel.set_manifest(&good);
    publish(&market, "1.0.1", 101);

    t.wipe();
    let (every, apps, upd) = (
        format!("update_every={}", market::DAY),
        format!("apps_url={}", market.url()),
        format!("update_url=https://127.0.0.1:{}/latest/download/{MANIFEST}", rel.port),
    );
    let fw = format!("fw_version={FROM}");
    let args = ["--model", "cores3", "--set", "usb=1", "--set", "battery=80", "--set", &fw];
    let args: Vec<&str> = args.iter().copied().chain(["--set", &every, "--set", &apps, "--set", &upd]).collect();
    t.boot_with(&args);
    market::install(t, "hello", &app_json("hello", "1.0.0"), &main_v(100));
    t.tap_at(60, ui::SETTINGS);
    t.tap_at(60, ui::row(3)); // Turn off after: never -> 1 min
    t.ctl(&["power=short", "advance=300"]); // home
    let mode = updates_row(t, 1); // check -> auto
    t.e(&["wifi", "set", "Home Net", "pw"]);
    let found = checked(t, RELEASE) && t.info("app_updates") == "1";
    t.check(mode == "auto" && found, "auto, the release and the app update known", |t| {
        format!("updates: {mode}, update: {}, app_updates: {}", t.info("update"), t.info("app_updates"))
    });

    t.e(&["run", "hello"]);
    let (log, off) = unplug_fw(t);
    let start = format!("auto: start fw={RELEASE} apps=1");
    let order = [start.as_str(), "apps: install hello: ok", "update: installed"];
    let ok = in_order(&log, &order) && in_order(&log, &["update: installed", "auto: off after update"]) && off;
    t.check(ok, "apps, then the firmware, then the new firmware's boot goes off", |_| {
        format!("off {off}: {}", said(&log))
    });
    let on = plug_in(t);
    let ok = on && t.info("slot") == "ota_1" && t.info("running") == "hello/main.lua" && t.info("ver") == FROM;
    t.check(ok, "turned on: the new firmware, and the app comes back", |t| {
        format!("on {on}, slot {}, running {}, ver {}", t.info("slot"), t.info("running"), t.info("ver"))
    });

    t.say("   USB at the reboot, a touch meanwhile: an ordinary boot");
    let found = t.until(5.0, |t| t.info("update") == RELEASE);
    let (log, on) = interrupted(t, &rel, &["usb=1"], "hello/main.lua");
    let ok = found && on && log.contains("auto: off after update: on USB power") && t.info("slot") == "ota_0";
    t.check(ok, "USB plugged in meanwhile: the boot after the update stays on, in the app", |_| {
        format!("found {found}, on {on}: {}", said(&log))
    });
    let found = checked(t, RELEASE);
    let (log, on) = interrupted(t, &rel, &["touch=160,120", "advance=150", "touch=-", "advance=250"], "hello/main.lua");
    let ok = found && on && !log.contains("auto: off after update") && t.info("slot") == "ota_1";
    t.check(ok, "touched meanwhile: the boot after the update stays on, in the app", |_| {
        format!("found {found}, on {on}: {}", said(&log))
    });
    t.ctl(&["usb=1"]);

    t.say("   never a release that won't run an installed app");
    let found = checked(t, RELEASE);
    rel.set_manifest(&manifest("v9.1.0", &bin_url(&rel, "v9.1.0"), &img, 2, 2)); // hello is lua_api 1
    let n = checks(t);
    t.advance(market::DAY);
    let breaks = found && t.until(5.0, |t| checks(t) > n && t.info("update") == "v9.1.0");
    let (log, off) = unplug(t);
    let ok = breaks && !log.contains("auto: ") && off;
    t.check(ok, "a release hello won't run: off without installing", |_| {
        format!("found {breaks}, off {off}: {}", said(&log))
    });
    let on = plug_in(t);
    let ok = on && t.info("update") == "v9.1.0" && t.info("slot") == "ota_1";
    t.check(ok, "... and it is still offered", |t| {
        format!("on {on}, update {}, slot {}", t.info("update"), t.info("slot"))
    });

    t.say("   the next boot into the menu says what was installed");
    rel.set_manifest(&good);
    publish(&market, "1.0.2", 102);
    t.ctl(&["power=short", "advance=300"]); // home: the off goes from the menu
    let n = checks(t);
    t.advance(market::DAY);
    let found = t.until(5.0, |t| checks(t) > n && t.info("update") == RELEASE && t.info("app_updates") == "1");
    let (log, off) = unplug_fw(t);
    let m = mark(t);
    t.ctl(&["usb=1"]);
    let toast = format!("menu: toast updated: firmware {RELEASE}, 1 app");
    let shown = t.until(5.0, |t| since(t, m).contains(&toast)) && t.info("running") == "-";
    t.check(found && off && shown, "turned on into the menu: a toast says what was installed", |t| {
        format!("found {found}, off {off}: {} / then: {}", said(&log), said(&since(t, m)))
    });
    t.stop();
}
